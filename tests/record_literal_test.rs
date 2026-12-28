//! Milestone 1.2 (Micro-Commit 2) tests: Record literals (`{ .k v }`),
//! `DotSymbol` unwrapping, mismatched collection delimiters, and new v1.0
//! `ForthicValue` variants (`Duration`, `Block`).

use forthic::interpreter::Interpreter;
use forthic::literals::{CompiledBlock, ForthicValue};
use indexmap::IndexMap;

fn run_pop(code: &str) -> ForthicValue {
    let mut interp = Interpreter::standard("UTC");
    interp.run(code).unwrap();
    interp.stack_pop().unwrap()
}

#[test]
fn record_literal_basic_nested_and_computed_values() {
    let val = run_pop(r#"{ .name "Rino" .age 10 20 + .nested { .ok TRUE .tags [ "a" "b" ] } }"#);

    let mut inner = IndexMap::new();
    inner.insert("ok".to_string(), ForthicValue::Bool(true));
    inner.insert(
        "tags".to_string(),
        ForthicValue::Array(vec![
            ForthicValue::String("a".to_string()),
            ForthicValue::String("b".to_string()),
        ]),
    );

    let mut expected = IndexMap::new();
    expected.insert("name".to_string(), ForthicValue::String("Rino".to_string()));
    expected.insert("age".to_string(), ForthicValue::Int(30));
    expected.insert("nested".to_string(), ForthicValue::Record(inner));

    assert_eq!(val, ForthicValue::Record(expected));
}

#[test]
fn record_literal_empty_and_dot_symbol_value() {
    assert_eq!(run_pop("{ }"), ForthicValue::Record(IndexMap::new()));

    // A dot-symbol in value position unwraps to a regular string (forthic-ts #50)
    let mut expected = IndexMap::new();
    expected.insert(
        "flag".to_string(),
        ForthicValue::String("other".to_string()),
    );
    assert_eq!(run_pop("{ .flag .other }"), ForthicValue::Record(expected));
}

#[test]
fn record_literal_requires_value_for_every_key() {
    let mut interp = Interpreter::standard("UTC");
    let err = interp.run("{ .a 1 .flag }").unwrap_err();
    assert!(
        err.to_string().contains("missing a value"),
        "expected missing value error, got: {err}"
    );
}

#[test]
fn record_literal_rejects_non_dot_symbol_key() {
    let mut interp = Interpreter::standard("UTC");
    let err = interp.run(r#"{ "a" 1 }"#).unwrap_err();
    assert!(
        err.to_string().contains("must be a .dot-symbol"),
        "expected dot-symbol key error, got: {err}"
    );
}

#[test]
fn record_literal_catches_key_consumed_by_word_inside_braces() {
    // Word consumes the preceding key: `LOWERCASE` eats `.k`, leaving String("k") in key slot (#67)
    let mut interp = Interpreter::standard("UTC");
    let err = interp.run("{ .k LOWERCASE }").unwrap_err();
    assert!(
        err.to_string().contains("must be a .dot-symbol"),
        "expected dot-symbol key error when LOWERCASE consumes .k, got: {err}"
    );

    // Extra value pushed in a pair puts a non-dot-symbol into the next key slot
    let mut interp2 = Interpreter::standard("UTC");
    let err2 = interp2.run("{ .a 1 2 }").unwrap_err();
    assert!(
        err2.to_string().contains("must be a .dot-symbol"),
        "expected dot-symbol key error for misaligned extra value, got: {err2}"
    );
}

#[test]
fn mismatched_and_unmatched_collection_delimiters_error() {
    let mut interp = Interpreter::standard("UTC");
    let err1 = interp.run("{ .a [ 1 2 }").unwrap_err();
    assert!(
        err1.to_string().contains("Mismatched collection delimiter"),
        "got: {err1}"
    );

    let mut interp2 = Interpreter::standard("UTC");
    let err2 = interp2.run("[ { .a 1 ]").unwrap_err();
    assert!(
        err2.to_string().contains("Mismatched collection delimiter"),
        "got: {err2}"
    );

    let mut interp3 = Interpreter::standard("UTC");
    let err3 = interp3.run("1 2 ]").unwrap_err();
    assert!(err3.to_string().contains("Unmatched ']'"), "got: {err3}");

    let mut interp4 = Interpreter::standard("UTC");
    let err4 = interp4.run("1 2 }").unwrap_err();
    assert!(err4.to_string().contains("Unmatched '}'"), "got: {err4}");
}

#[test]
fn dot_symbol_unwraps_on_pop_and_preserves_on_pop_raw() {
    let mut interp = Interpreter::standard("UTC");
    interp.run(".alpha .beta").unwrap();

    assert_eq!(
        interp.get_stack_mut().pop_raw().unwrap(),
        ForthicValue::DotSymbol("beta".to_string())
    );
    assert_eq!(
        interp.stack_pop().unwrap(),
        ForthicValue::String("alpha".to_string())
    );
}

#[test]
fn duration_and_block_value_variants_work() {
    let dur = ForthicValue::Duration(chrono::Duration::days(14));
    assert!(dur.is_truthy());

    let blk = ForthicValue::Block(CompiledBlock::new(Vec::new(), Vec::new()));
    assert!(blk.is_truthy());
}
