//! Batch 3 words: records & JQ paths (plans/WORD-INVENTORY.md)
//! Documented divergences from ts: records iterate/index/enumerate in
//! INSERTION order (ts sorts keys as a JS-object-order workaround);
//! strict integer parsing in [n]; OMIT stringifies drop keys.

// ForthicError is large; accepted trade-off (see lib.rs / backlog item 11)
#![allow(clippy::result_large_err)]

use forthic::interpreter::Interpreter;
use forthic::literals::ForthicValue;

fn run(code: &str) -> ForthicValue {
    let mut interp = Interpreter::standard("UTC");
    interp.run(code).unwrap();
    interp.get_stack_mut().pop().unwrap()
}

fn run_err(code: &str) -> forthic::errors::ForthicError {
    let mut interp = Interpreter::standard("UTC");
    interp.run(code).unwrap_err()
}

fn s(v: &str) -> ForthicValue {
    ForthicValue::String(v.to_string())
}

fn ints(values: &[i64]) -> ForthicValue {
    ForthicValue::Array(values.iter().map(|i| ForthicValue::Int(*i)).collect())
}

fn record_keys(value: &ForthicValue) -> Vec<String> {
    match value {
        ForthicValue::Record(rec) => rec.keys().cloned().collect(),
        other => panic!("expected record, got {other:?}"),
    }
}

/// users: [{name: alice, tags: [a b]}, {name: bob, tags: [c]}]
const USERS: &str = "[ [ [ 'name' 'alice' ] [ 'tags' [ 'a' 'b' ] ] ] FROM-ENTRIES \
                       [ [ 'name' 'bob' ] [ 'tags' [ 'c' ] ] ] FROM-ENTRIES ]";

// ===== GET =====

#[test]
fn test_get_string_paths() {
    assert_eq!(
        run("[ [ 'a' [ [ 'b' 7 ] ] FROM-ENTRIES ] ] FROM-ENTRIES 'a.b' GET"),
        ForthicValue::Int(7)
    );
    assert_eq!(run(&format!("{USERS} '[0].name' GET")), s("alice"));
    assert_eq!(run("[ 10 20 30 ] '[-1]' GET"), ForthicValue::Int(30));
    // Quoted keys for names with dots/brackets
    assert_eq!(
        run("[ [ 'a.b' 5 ] ] FROM-ENTRIES '[\"a.b\"]' GET"),
        ForthicValue::Int(5)
    );
}

#[test]
fn test_get_misses_are_null() {
    assert_eq!(
        run("[ [ 'a' 1 ] ] FROM-ENTRIES 'zzz' GET"),
        ForthicValue::Null
    );
    assert_eq!(
        run("[ [ 'a' 1 ] ] FROM-ENTRIES 'a.b.c' GET"),
        ForthicValue::Null
    );
    assert_eq!(run("[ 1 ] '[9]' GET"), ForthicValue::Null);
    assert_eq!(run("NULL 'a' GET"), ForthicValue::Null);
}

#[test]
fn test_get_field_on_list_gives_guiding_error() {
    // forthic-ts #64: reading a field from a list errors with [].field / [0].field hint
    let err = run_err(&format!("{USERS} '.name' GET"));
    let msg = err.to_string();
    assert!(
        msg.contains("list (length 2)") && msg.contains("[].name") && msg.contains("[0].name"),
        "got: {msg}"
    );
}

#[test]
fn test_get_iterate_flattens_conditionally() {
    // Single []: one level of mapping, flat result
    assert_eq!(
        run(&format!("{USERS} '[].name' GET")),
        ForthicValue::Array(vec![s("alice"), s("bob")])
    );
    // .[].tags -> array of arrays (no later iterate)
    assert_eq!(
        run(&format!("{USERS} '[].tags' GET")),
        ForthicValue::Array(vec![
            ForthicValue::Array(vec![s("a"), s("b")]),
            ForthicValue::Array(vec![s("c")]),
        ])
    );
    // .[].tags[] -> flattened
    assert_eq!(
        run(&format!("{USERS} '[].tags[]' GET")),
        ForthicValue::Array(vec![s("a"), s("b"), s("c")])
    );
}

#[test]
fn test_get_array_paths_are_dynamic_keys() {
    assert_eq!(run(&format!("{USERS} [ 0 'tags' 1 ] GET")), s("b"));
}

#[test]
fn test_get_record_index_uses_insertion_order() {
    // Documented divergence: ts indexes records by sorted keys; rs by
    // insertion order (z first here)
    assert_eq!(
        run("[ [ 'z' 1 ] [ 'a' 2 ] ] FROM-ENTRIES '[0]' GET"),
        ForthicValue::Int(1)
    );
}

#[test]
fn test_jq_path_strict_integer_parse() {
    // ts parseInt('1x') == 1 silently; rs errors (fixed by design)
    let err = run_err("[ 1 2 ] '[1x]' GET");
    assert!(err.to_string().contains("invalid index"), "got: {err}");
}

// ===== SET (uniform `container path value` order) =====

#[test]
fn test_set_deep_with_autocreate() {
    // Missing intermediates auto-create by NEXT segment kind
    let result = run("NULL 'a.b[0]' 42 SET");
    assert_eq!(run_code_on(&result, "'a.b' GET"), ints(&[42]));
    // Existing values untouched elsewhere
    let result = run("[ [ 'keep' 1 ] ] FROM-ENTRIES 'new' 2 SET");
    assert_eq!(record_keys(&result), vec!["keep", "new"]);
}

fn run_code_on(value: &ForthicValue, code: &str) -> ForthicValue {
    let mut interp = Interpreter::standard("UTC");
    interp.stack_push(value.clone());
    interp.run(code).unwrap();
    interp.get_stack_mut().pop().unwrap()
}

#[test]
fn test_set_pads_arrays_with_null() {
    // ts leaves JS holes; rs pads explicitly
    let result = run("[ 1 ] '[3]' 9 SET");
    assert_eq!(
        result,
        ForthicValue::Array(vec![
            ForthicValue::Int(1),
            ForthicValue::Null,
            ForthicValue::Null,
            ForthicValue::Int(9)
        ])
    );
}

#[test]
fn test_set_rejects_iterate_and_bad_shapes() {
    let err = run_err("[ [ 'a' 1 ] ] FROM-ENTRIES 'a[]' 5 SET");
    assert!(
        err.to_string().contains("[] iteration not supported"),
        "got: {err}"
    );
    let err = run_err("[ 1 2 ] 'field' 5 SET");
    assert!(err.to_string().contains("cannot set field"), "got: {err}");
    let err = run_err("[ 1 2 ] '[-1]' 5 SET");
    assert!(err.to_string().contains("negative set index"), "got: {err}");
}

#[test]
fn test_set_empty_path_replaces_container() {
    assert_eq!(run("[ 1 2 ] '' 42 SET"), ForthicValue::Int(42));
}

// ===== DEL =====

#[test]
fn test_del() {
    let result = run("[ [ 'a' 1 ] [ 'b' 2 ] ] FROM-ENTRIES 'a' DEL");
    assert_eq!(record_keys(&result), vec!["b"]);
    // Array delete shifts left
    assert_eq!(run("[ 1 2 3 ] '[1]' DEL"), ints(&[1, 3]));
    // Missing paths: silent no-op
    let result = run("[ [ 'a' 1 ] ] FROM-ENTRIES 'x.y.z' DEL");
    assert_eq!(record_keys(&result), vec!["a"]);
    // Iterate rejected
    let err = run_err("[ [ 'a' 1 ] ] FROM-ENTRIES '[]' DEL");
    assert!(
        err.to_string().contains("not supported in delete"),
        "got: {err}"
    );
}

// ===== MERGE / PICK / OMIT =====

#[test]
fn test_merge_shallow_rec2_wins() {
    let result =
        run("[ [ 'a' 1 ] [ 'b' 2 ] ] FROM-ENTRIES [ [ 'b' 20 ] [ 'c' 3 ] ] FROM-ENTRIES MERGE");
    assert_eq!(
        record_keys(&result),
        vec!["a", "b", "c"],
        "shared keys keep rec1's position"
    );
    assert_eq!(run_code_on(&result, "'b' GET"), ForthicValue::Int(20));
    // Non-records coerce to empty
    let result = run("NULL [ [ 'x' 1 ] ] FROM-ENTRIES MERGE");
    assert_eq!(record_keys(&result), vec!["x"]);
}

#[test]
fn test_pick_and_omit() {
    let rec = "[ [ 'a' 1 ] [ 'b' 2 ] [ 'c' 3 ] ] FROM-ENTRIES";
    let picked = run(&format!("{rec} [ 'c' 'a' 'zzz' ] PICK"));
    assert_eq!(
        record_keys(&picked),
        vec!["c", "a"],
        "keys-list order; missing skipped"
    );
    let omitted = run(&format!("{rec} [ 'b' ] OMIT"));
    assert_eq!(record_keys(&omitted), vec!["a", "c"]);
    // OMIT stringifies drop keys ([ 1 ] matches key "1" — ts's === Set
    // misses this; fixed by design)
    let omitted = run("[ [ '1' 'x' ] [ 'b' 2 ] ] FROM-ENTRIES [ 1 ] OMIT");
    assert_eq!(record_keys(&omitted), vec!["b"]);
}

// ===== HAS-KEY? / DELETE =====

#[test]
fn test_has_key_is_presence_not_nonnull() {
    assert_eq!(
        run("[ [ 'a' NULL ] ] FROM-ENTRIES 'a' CONTAINS?"),
        ForthicValue::Bool(true)
    );
    assert_eq!(
        run("[ [ 'a' 1 ] ] FROM-ENTRIES 'z' CONTAINS?"),
        ForthicValue::Bool(false)
    );
    assert_eq!(run("NULL 'a' CONTAINS?"), ForthicValue::Bool(false));
}

#[test]
fn test_del_is_copy_on_write_flavor() {
    let result = run("[ [ 'z' 1 ] [ 'a' 2 ] [ 'm' 3 ] ] FROM-ENTRIES 'z' DEL");
    assert_eq!(
        record_keys(&result),
        vec!["a", "m"],
        "order preserved (shift_remove)"
    );
    // Arrays: index delete
    assert_eq!(run("[ 1 2 3 ] '[-1]' DEL"), ints(&[1, 2]));
    assert_eq!(run("[ 1 2 ] '[9]' DEL"), ints(&[1, 2]));
}

// ===== TO-ENTRIES / FROM-ENTRIES =====

#[test]
fn test_entries_round_trip_in_insertion_order() {
    // Documented divergence: ts sorts TO-ENTRIES by key; rs preserves
    // insertion order, making the round trip an identity
    let entries = run("[ [ 'z' 1 ] [ 'a' 2 ] ] FROM-ENTRIES TO-ENTRIES");
    assert_eq!(
        entries,
        ForthicValue::Array(vec![
            ForthicValue::Array(vec![s("z"), ForthicValue::Int(1)]),
            ForthicValue::Array(vec![s("a"), ForthicValue::Int(2)]),
        ])
    );
    let back = run("[ [ 'z' 1 ] [ 'a' 2 ] ] FROM-ENTRIES TO-ENTRIES FROM-ENTRIES");
    assert_eq!(record_keys(&back), vec!["z", "a"]);
}

#[test]
fn test_entries_to_rec_validates_pairs() {
    let err = run_err("[ [ 'a' 1 2 ] ] FROM-ENTRIES");
    assert!(err.to_string().contains("exactly 2 elements"), "got: {err}");
    let err = run_err("[ 5 ] FROM-ENTRIES");
    assert!(err.to_string().contains("[key, value] array"), "got: {err}");
    // Duplicate keys: later wins, first position kept
    let rec = run("[ [ 'a' 1 ] [ 'b' 2 ] [ 'a' 9 ] ] FROM-ENTRIES");
    assert_eq!(record_keys(&rec), vec!["a", "b"]);
    assert_eq!(run_code_on(&rec, "'a' GET"), ForthicValue::Int(9));
}
