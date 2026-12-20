//! Batch 2 words: higher-order, sorting, grouping (plans/WORD-INVENTORY.md)
//! Contracts per the ts implementation spec; sanctioned deviations noted
//! inline (structural equality for KEY-OF/UNIQUE-BY, natural_cmp for key
//! comparison, insertion order everywhere).

// ForthicError is large; accepted trade-off (see lib.rs / backlog item 11)
#![allow(clippy::result_large_err)]

use forthic::interpreter::Interpreter;
use forthic::literals::ForthicValue;

fn run(code: &str) -> ForthicValue {
    let mut interp = Interpreter::standard("UTC");
    interp.run(code).unwrap();
    interp.get_stack_mut().pop().unwrap()
}

fn run_all(code: &str) -> Vec<ForthicValue> {
    let mut interp = Interpreter::standard("UTC");
    interp.run(code).unwrap();
    interp.get_stack().items().to_vec()
}

fn ints(values: &[i64]) -> ForthicValue {
    ForthicValue::Array(values.iter().map(|i| ForthicValue::Int(*i)).collect())
}

fn s(v: &str) -> ForthicValue {
    ForthicValue::String(v.to_string())
}

fn record_keys(value: &ForthicValue) -> Vec<String> {
    match value {
        ForthicValue::Record(rec) => rec.keys().cloned().collect(),
        other => panic!("expected record, got {other:?}"),
    }
}

fn rec_get<'a>(value: &'a ForthicValue, key: &str) -> &'a ForthicValue {
    match value {
        ForthicValue::Record(rec) => rec.get(key).unwrap_or(&ForthicValue::Null),
        other => panic!("expected record, got {other:?}"),
    }
}

// ===== FILTER / EACH / REDUCE / FIND / COUNT =====

#[test]
fn test_filter_arrays_and_records() {
    assert_eq!(run("[ 1 2 3 4 ] ( 2 > ) FILTER"), ints(&[3, 4]));
    // Record in -> record out, insertion order kept
    let result = run("[ [ 'z' 1 ] [ 'a' 5 ] [ 'm' 2 ] ] FROM-ENTRIES ( 2 > ) FILTER");
    assert_eq!(record_keys(&result), vec!["a"]);
}

#[test]
fn test_filter_with_key() {
    // Keep elements whose INDEX is > 0 (key pushed beneath value; drop value)
    assert_eq!(
        run("[ 10 20 30 ] ( DROP 0 > ) [ .with_key TRUE ] ~> FILTER"),
        ints(&[20, 30])
    );
}

#[test]
fn test_each_leaves_results_on_stack() {
    let stack = run_all("[ 1 2 3 ] ( 2 * ) EACH");
    assert_eq!(
        stack,
        vec![
            ForthicValue::Int(2),
            ForthicValue::Int(4),
            ForthicValue::Int(6)
        ]
    );
}

#[test]
fn test_reduce() {
    assert_eq!(run("[ 1 2 3 4 ] 0 ( + ) REDUCE"), ForthicValue::Int(10));
    // Record reduces over values
    assert_eq!(
        run("[ [ 'a' 2 ] [ 'b' 3 ] ] FROM-ENTRIES 1 ( * ) REDUCE"),
        ForthicValue::Int(6)
    );
    // Null container -> initial
    assert_eq!(run("NULL 42 ( + ) REDUCE"), ForthicValue::Int(42));
}

#[test]
fn test_find_short_circuits() {
    assert_eq!(run("[ 1 5 2 ] ( 3 > ) FIND"), ForthicValue::Int(5));
    assert_eq!(run("[ 1 2 ] ( 10 > ) FIND"), ForthicValue::Null);
    assert_eq!(
        run("[ 1 'two' ] ( STRING? NOT ) FIND"),
        ForthicValue::Int(1)
    );
}

#[test]
fn test_polymorphic_count() {
    assert_eq!(run("[ 1 5 2 6 ] COUNT"), ForthicValue::Int(4));
    assert_eq!(run("[ 1 5 2 6 ] ( 3 > ) FILTER COUNT"), ForthicValue::Int(2));
    assert_eq!(run("{ .a 1 .b 2 } COUNT"), ForthicValue::Int(2));
    assert_eq!(run("'hello 🦀' COUNT"), ForthicValue::Int(7));
    assert_eq!(run("NULL COUNT"), ForthicValue::Int(0));
}

// ===== SORT family =====

#[test]
fn test_sort_natural() {
    assert_eq!(run("[ 3 1 2 ] SORT"), ints(&[1, 2, 3]));
    // NULL sorts last
    assert_eq!(
        run("[ 3 NULL 1 ] SORT"),
        ForthicValue::Array(vec![
            ForthicValue::Int(1),
            ForthicValue::Int(3),
            ForthicValue::Null
        ])
    );
    // Strings lexicographic
    assert_eq!(
        run("[ 'b' 'a' ] SORT"),
        ForthicValue::Array(vec![s("a"), s("b")])
    );
    // Int and Float share the number line
    assert_eq!(
        run("[ 2.5 1 3 ] SORT"),
        ForthicValue::Array(vec![
            ForthicValue::Int(1),
            ForthicValue::Float(2.5),
            ForthicValue::Int(3)
        ])
    );
}

#[test]
fn test_sort_comparator_is_a_key_function() {
    assert_eq!(
        run("[ 1 3 2 ] [ .comparator ( -1 * ) ] ~> SORT"),
        ints(&[3, 2, 1])
    );
}

#[test]
fn test_sort_non_array_passes_through() {
    let result = run("[ [ 'z' 1 ] ] FROM-ENTRIES SORT");
    assert_eq!(record_keys(&result), vec!["z"]);
    assert_eq!(run("NULL SORT"), ForthicValue::Null);
}

#[test]
fn test_sort_by_stable_ties() {
    // Equal keys keep input order (decorate-stable-sort-undecorate)
    assert_eq!(
        run("[ 21 11 22 12 ] ( 10 MOD ) SORT-BY"),
        ints(&[21, 11, 22, 12])
    );
    assert_eq!(run("[ 3 1 2 ] ( DUP * ) SORT-BY"), ints(&[1, 2, 3]));
}

#[test]
fn test_min_by_max_by() {
    assert_eq!(run("[ 3 1 2 ] ( DUP * ) MIN-BY"), ForthicValue::Int(1));
    assert_eq!(run("[ 3 1 2 ] ( DUP * ) MAX-BY"), ForthicValue::Int(3));
    // Empty and non-array -> NULL
    assert_eq!(run("[ ] ( DUP ) MIN-BY"), ForthicValue::Null);
    assert_eq!(run("NULL ( DUP ) MAX-BY"), ForthicValue::Null);
    // Ties keep the EARLIEST element: both have key 1
    assert_eq!(run("[ -1 1 ] ( DUP * ) MIN-BY"), ForthicValue::Int(-1));
}

#[test]
fn test_unique_by_keeps_first() {
    assert_eq!(run("[ 21 11 31 12 ] ( 10 MOD ) UNIQUE-BY"), ints(&[21, 12]));
}


// ===== Grouping =====

#[test]
fn test_group_by() {
    let result = run("[ 1 2 3 4 5 ] ( 2 MOD ) GROUP-BY");
    assert_eq!(
        record_keys(&result),
        vec!["1", "0"],
        "first-encounter order"
    );
    assert_eq!(rec_get(&result, "1"), &ints(&[1, 3, 5]));
    assert_eq!(rec_get(&result, "0"), &ints(&[2, 4]));
}

#[test]
fn test_group_by_field_with_multi_membership() {
    let code = "[ { .name 'a' .tags [ 'x' 'y' ] } \
                  { .name 'b' .tags [ 'x' ] } ] 'tags' GROUP-BY";
    let result = run(code);
    assert_eq!(record_keys(&result), vec!["x", "y"]);
    match rec_get(&result, "x") {
        ForthicValue::Array(items) => assert_eq!(items.len(), 2, "a and b both tagged x"),
        other => panic!("expected array, got {other:?}"),
    }
}







// ===== ZIP-WITH / TIMES-RUN / MAP-AT =====







