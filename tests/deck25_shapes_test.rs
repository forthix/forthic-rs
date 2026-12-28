//! Milestone 1.3 (Micro-Commit 4) tests: Deck 25 categorical data shapes
//! (`GROUP-BY`, `INDEX-BY`, `JOIN-BY`, `MERGE-BY`, `GLUE`), polymorphic `COUNT`,
//! and explicit `WordProperties` (`lossy` / `dropped_state`).

use forthic::interpreter::Interpreter;
use forthic::literals::ForthicValue;

fn run(code: &str) -> ForthicValue {
    let mut interp = Interpreter::standard("UTC");
    interp.run(code).unwrap();
    interp.stack_pop().unwrap()
}

fn run_err(code: &str) -> String {
    let mut interp = Interpreter::standard("UTC");
    interp.run(code).unwrap_err().to_string()
}

fn record_keys(value: &ForthicValue) -> Vec<String> {
    match value {
        ForthicValue::Record(r) => r.keys().cloned().collect(),
        other => panic!("expected Record, got {other:?}"),
    }
}

#[test]
fn index_by_builds_unique_fiber_and_errors_on_collision() {
    let res = run(r#"[ { .id "u1" .name "Alice" } { .id "u2" .name "Bob" } ] "id" INDEX-BY"#);
    assert_eq!(record_keys(&res), vec!["u1", "u2"]);

    // Works with a ( ... ) block too
    let res_block =
        run(r#"[ { .id "u1" .name "Alice" } { .id "u2" .name "Bob" } ] ( "id" GET ) INDEX-BY"#);
    assert_eq!(res_block, res);

    // Duplicate key collision errors loudly (Deck 25.15)
    let err = run_err(r#"[ { .id "u1" .name "Alice" } { .id "u1" .name "Clone" } ] "id" INDEX-BY"#);
    assert!(
        err.contains("INDEX-BY collision") && err.contains("u1"),
        "got: {err}"
    );
}

#[test]
fn join_by_pullback_aligns_matching_keys_and_excludes_unmatched() {
    let code = r#"
        [ { .label "auth" .sha "c1" } { .label "cli" .sha "c2" } ] .commits STORE
        [ { .label "auth" .num 10 } { .label "docs" .num 11 } ]   .issues  STORE
        .commits LOAD .issues LOAD "label" JOIN-BY
    "#;
    let joined = run(code);
    // Inner pullback: only "auth" appears in both commits and issues
    assert_eq!(record_keys(&joined), vec!["auth"]);

    let auth = match &joined {
        ForthicValue::Record(r) => r.get("auth").unwrap(),
        _ => unreachable!(),
    };
    let ForthicValue::Record(pair) = auth else {
        panic!("expected left/right record, got {auth:?}");
    };
    assert_eq!(
        match pair.get("left").unwrap() {
            ForthicValue::Array(a) => a.len(),
            _ => 0,
        },
        1
    );
    assert_eq!(
        match pair.get("right").unwrap() {
            ForthicValue::Array(a) => a.len(),
            _ => 0,
        },
        1
    );
}

#[test]
fn merge_by_pushout_preserves_union_of_keys() {
    let code = r#"
        [ { .label "auth" .sha "c1" } { .label "cli" .sha "c2" } ] .commits STORE
        [ { .label "auth" .num 10 } { .label "docs" .num 11 } ]   .issues  STORE
        .commits LOAD .issues LOAD "label" MERGE-BY
    "#;
    let merged = run(code);
    // Pushout: all 3 keys preserved in encounter order
    assert_eq!(record_keys(&merged), vec!["auth", "cli", "docs"]);

    let mut interp = Interpreter::standard("UTC");
    interp.stack_push(merged);
    interp
        .run("DUP 'docs.left' GET COUNT SWAP 'docs.right' GET COUNT")
        .unwrap();
    let right_count = interp.stack_pop().unwrap();
    let left_count = interp.stack_pop().unwrap();
    assert_eq!(left_count, ForthicValue::Int(0));
    assert_eq!(right_count, ForthicValue::Int(1));
}

#[test]
fn glue_strict_sheaf_merge_accepts_agreement_and_rejects_conflict() {
    // Disjoint keys + agreeing overlap succeeds
    let ok = run(r#"{ .a 1 .shared "same" } { .shared "same" .b 2 } GLUE"#);
    assert_eq!(record_keys(&ok), vec!["a", "shared", "b"]);

    // Conflicting overlap errors loudly (Deck 25.16)
    let err = run_err(r#"{ .a 1 .shared "v1" } { .shared "v2" .b 2 } GLUE"#);
    assert!(
        err.contains("GLUE conflict") && err.contains("shared"),
        "got: {err}"
    );
}

#[test]
fn deck25_words_declare_accurate_lossy_and_dropped_state_metadata() {
    let interp = Interpreter::standard("UTC");

    let join_props = interp
        .cur_module()
        .find_word("JOIN-BY")
        .unwrap()
        .properties();
    assert!(join_props.pure);
    assert!(join_props.lossy);
    assert!(join_props.dropped_state.is_some());

    let merge_props = interp
        .cur_module()
        .find_word("MERGE-BY")
        .unwrap()
        .properties();
    assert!(merge_props.pure);
    assert!(!merge_props.lossy);

    let index_props = interp
        .cur_module()
        .find_word("INDEX-BY")
        .unwrap()
        .properties();
    assert!(index_props.pure);
    assert!(!index_props.lossy);

    let glue_props = interp.cur_module().find_word("GLUE").unwrap().properties();
    assert!(glue_props.pure);
    assert!(glue_props.idempotent);
    assert!(!glue_props.lossy);
}
