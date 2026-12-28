//! Integration tests for Pass 2 option-collapsed v1.0 words (`{ .opt val } ~>`)
//! and compile-time `UnknownWord` fix hints.

use forthic::{ForthicValue, Interpreter};

fn run(code: &str) -> ForthicValue {
    let mut interp = Interpreter::standard("UTC");
    interp.run(code).unwrap();
    interp.stack_pop().unwrap()
}

#[test]
fn test_unwrap_with_default_option_including_null() {
    // Error outcome falls back to .default
    assert_eq!(
        run(r#"( DROP ) TRY { .default "fallback" } ~> UNWRAP"#),
        ForthicValue::String("fallback".into())
    );
    // NULL is a valid .default
    assert_eq!(
        run(r#"( DROP ) TRY { .default NULL } ~> UNWRAP"#),
        ForthicValue::Null
    );
    // Ok(NULL) wins over .default
    assert_eq!(
        run(r#"( NULL ) TRY { .default "unused" } ~> UNWRAP"#),
        ForthicValue::Null
    );
}

#[test]
fn test_to_json_pretty_option() {
    let compact = run(r#"{ .a 1 .b 2 } TO-JSON"#);
    let pretty = run(r#"{ .a 1 .b 2 } { .pretty TRUE } ~> TO-JSON"#);
    assert_eq!(compact, ForthicValue::String(r#"{"a":1,"b":2}"#.into()));
    let pretty_s = pretty.as_string().unwrap();
    assert!(
        pretty_s.contains('\n'),
        "expected indented JSON: {pretty_s}"
    );
    assert!(pretty_s.contains("\"a\": 1"));
}

#[test]
fn test_replace_literal_and_regex_option() {
    // Literal by default
    assert_eq!(
        run(r#""a.b.c" "." "-" REPLACE"#),
        ForthicValue::String("a-b-c".into())
    );
    // Regex when { .regex TRUE } ~>
    assert_eq!(
        run(r#""order-42-item-7" "[0-9]+" "N" { .regex TRUE } ~> REPLACE"#),
        ForthicValue::String("order-N-item-N".into())
    );
}

#[test]
fn test_re_match_single_and_all_option() {
    // Single match
    assert_eq!(
        run(r#""id=12 id=34" "id=([0-9]+)" RE-MATCH"#),
        ForthicValue::Array(vec![
            ForthicValue::String("id=12".into()),
            ForthicValue::String("12".into()),
        ])
    );
    // All matches via { .all TRUE } ~>
    assert_eq!(
        run(r#""id=12 id=34" "id=([0-9]+)" { .all TRUE } ~> RE-MATCH"#),
        ForthicValue::Array(vec![
            ForthicValue::String("12".into()),
            ForthicValue::String("34".into()),
        ])
    );
}

#[test]
fn test_to_string_digits_option() {
    assert_eq!(
        run(r#"3.14159 { .digits 2 } ~> TO-STRING"#),
        ForthicValue::String("3.14".into())
    );
    assert_eq!(
        run(r#"42 { .digits 2 } ~> TO-STRING"#),
        ForthicValue::String("42.00".into())
    );
}

#[test]
fn test_sort_by_field_or_block_and_desc_option() {
    // Natural descending
    assert_eq!(
        run(r#"[ 3 1 4 2 ] { .desc TRUE } ~> SORT"#),
        ForthicValue::Array(vec![
            ForthicValue::Int(4),
            ForthicValue::Int(3),
            ForthicValue::Int(2),
            ForthicValue::Int(1),
        ])
    );
    // Sort by field name
    let by_field = run(
        r#"[ { .name "b" .age 30 } { .name "a" .age 20 } ] { .by "age" } ~> SORT ( "name" GET ) MAP"#,
    );
    assert_eq!(
        by_field,
        ForthicValue::Array(vec![
            ForthicValue::String("a".into()),
            ForthicValue::String("b".into()),
        ])
    );
    // Sort by block descending
    let by_block_desc = run(
        r#"[ { .name "a" .age 20 } { .name "b" .age 30 } ] { .by ( "age" GET ) .desc TRUE } ~> SORT ( "name" GET ) MAP"#,
    );
    assert_eq!(
        by_block_desc,
        ForthicValue::Array(vec![
            ForthicValue::String("b".into()),
            ForthicValue::String("a".into()),
        ])
    );
}

#[test]
fn test_unique_by_field_or_block() {
    let by_field = run(
        r#"[ { .id 1 .v "first" } { .id 2 .v "ok" } { .id 1 .v "dup" } ] { .by "id" } ~> UNIQUE ( "v" GET ) MAP"#,
    );
    assert_eq!(
        by_field,
        ForthicValue::Array(vec![
            ForthicValue::String("first".into()),
            ForthicValue::String("ok".into()),
        ])
    );
    let by_block =
        run(r#"[ { .id 1 .v "first" } { .id 1 .v "dup" } ] { .by ( "id" GET ) } ~> UNIQUE COUNT"#);
    assert_eq!(by_block, ForthicValue::Int(1));
}

#[test]
fn test_min_and_max_by_field_or_block() {
    let min_item = run(
        r#"[ { .name "a" .score 50 } { .name "b" .score 10 } { .name "c" .score 30 } ] { .by "score" } ~> MIN "name" GET"#,
    );
    assert_eq!(min_item, ForthicValue::String("b".into()));

    let max_item = run(
        r#"[ { .name "a" .score 50 } { .name "b" .score 10 } { .name "c" .score 90 } ] { .by ( "score" GET ) } ~> MAX "name" GET"#,
    );
    assert_eq!(max_item, ForthicValue::String("c".into()));
}

#[test]
fn test_pass2_compile_time_unknown_word_hints() {
    let interp = Interpreter::standard("UTC");
    for (word, expected) in [
        ("UNWRAP-OR", ".default"),
        ("JSON-PRETTIFY", ".pretty"),
        ("RE-REPLACE", ".regex"),
        ("RE-MATCH-ALL", ".all"),
        ("FORMAT-FIXED", ".digits"),
        ("SORT-BY", ".by"),
        ("UNIQUE-BY", ".by"),
        ("MIN-BY", ".by"),
        ("MAX-BY", ".by"),
        ("CONCAT", "JOIN"),
    ] {
        let msg = interp.compile(word).unwrap_err().to_string();
        assert!(
            msg.contains(expected),
            "expected hint for '{word}' to contain '{expected}', got: {msg}"
        );
    }
}

#[test]
fn test_polymorphic_contains_q_arrays_records_strings() {
    // Array element membership
    assert_eq!(run("[ 1 2 3 ] 2 CONTAINS?"), ForthicValue::Bool(true));
    assert_eq!(run("[ 1 2 3 ] 9 CONTAINS?"), ForthicValue::Bool(false));
    // Record key presence (even when value is NULL)
    assert_eq!(
        run(r#"{ .a NULL } "a" CONTAINS?"#),
        ForthicValue::Bool(true)
    );
    assert_eq!(run(r#"{ .a 1 } "z" CONTAINS?"#), ForthicValue::Bool(false));
    // String substring match
    assert_eq!(
        run(r#""hello world" "world" CONTAINS?"#),
        ForthicValue::Bool(true)
    );
    assert_eq!(
        run(r#""hello world" "xyz" CONTAINS?"#),
        ForthicValue::Bool(false)
    );
}

#[test]
fn test_type_of_canonical_names_and_pass3_hints() {
    assert_eq!(run("NULL TYPE-OF"), ForthicValue::String("null".into()));
    assert_eq!(run("TRUE TYPE-OF"), ForthicValue::String("bool".into()));
    assert_eq!(run("42 TYPE-OF"), ForthicValue::String("number".into()));
    assert_eq!(run("3.14 TYPE-OF"), ForthicValue::String("number".into()));
    assert_eq!(
        run(r#""hi" TYPE-OF"#),
        ForthicValue::String("string".into())
    );
    assert_eq!(run("[ 1 2 ] TYPE-OF"), ForthicValue::String("array".into()));
    assert_eq!(
        run("{ .a 1 } TYPE-OF"),
        ForthicValue::String("record".into())
    );
    assert_eq!(run("TODAY TYPE-OF"), ForthicValue::String("date".into()));
    assert_eq!(run("NOW TYPE-OF"), ForthicValue::String("datetime".into()));
    assert_eq!(
        run("14 DAYS TYPE-OF"),
        ForthicValue::String("duration".into())
    );
    assert_eq!(run("( 1 + ) TYPE-OF"), ForthicValue::String("block".into()));

    let interp = Interpreter::standard("UTC");
    for (word, expected) in [
        ("HAS-KEY?", "CONTAINS?"),
        ("NULL?", "NULL =="),
        ("ARRAY?", "TYPE-OF"),
        ("RECORD?", "TYPE-OF"),
        ("STRING?", "TYPE-OF"),
        ("NUMBER?", "TYPE-OF"),
    ] {
        let msg = interp.compile(word).unwrap_err().to_string();
        assert!(
            msg.contains(expected),
            "expected hint for '{word}' to contain '{expected}', got: {msg}"
        );
    }
}
