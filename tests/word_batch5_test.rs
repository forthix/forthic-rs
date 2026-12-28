//! Batch 5 words: math & datetime round-out (plans/WORD-INVENTORY.md)
//!
//! Documented divergences from ts: strict parsing in TO-DATE (ts's arbitrary
//! new Date() leniency beyond month-name forms is not reproduced);
//! non-numeric PRODUCT elements are NULL (no JS string coercion);
//! FORMAT-FIXED formats >=1e21 in plain decimal (no exponential quirk).

// ForthicError is large; accepted trade-off (see lib.rs / backlog item 11)
#![allow(clippy::result_large_err)]

use chrono::{NaiveDate, NaiveTime};
use forthic::interpreter::Interpreter;
use forthic::literals::ForthicValue;

fn run(code: &str) -> ForthicValue {
    let mut interp = Interpreter::standard("UTC");
    interp.run(code).unwrap();
    interp.get_stack_mut().pop().unwrap()
}

#[allow(dead_code)]
fn run_err(code: &str) -> forthic::errors::ForthicError {
    let mut interp = Interpreter::standard("UTC");
    interp.run(code).unwrap_err()
}

fn run_tz(tz: &str, code: &str) -> ForthicValue {
    let mut interp = Interpreter::standard(tz);
    interp.run(code).unwrap();
    interp.get_stack_mut().pop().unwrap()
}

#[allow(dead_code)]
fn s(v: &str) -> ForthicValue {
    ForthicValue::String(v.to_string())
}

fn date(y: i32, m: u32, d: u32) -> ForthicValue {
    ForthicValue::Date(NaiveDate::from_ymd_opt(y, m, d).unwrap())
}

#[allow(dead_code)]
fn time(h: u32, m: u32) -> ForthicValue {
    ForthicValue::Time(NaiveTime::from_hms_opt(h, m, 0).unwrap())
}

// ===== PRODUCT =====

// ===== SQRT =====

// ===== CLAMP =====

// ===== FORMAT-FIXED =====

// ===== AM / PM =====

// ===== DAYS-BETWEEN (replaces classic SUBTRACT-DATES) =====

#[test]
fn test_days_between_is_date1_minus_date2() {
    assert_eq!(
        run("'2026-01-10' TO-DATE '2026-01-01' TO-DATE DAYS-BETWEEN"),
        ForthicValue::Int(9)
    );
    assert_eq!(
        run("'2024-01-15' TO-DATE '2024-01-25' TO-DATE DAYS-BETWEEN"),
        ForthicValue::Int(-10),
        "sign convention identical to the dropped SUBTRACT-DATES"
    );
    assert_eq!(
        run("'2024-01-15' TO-DATE '2024-01-15' TO-DATE DAYS-BETWEEN"),
        ForthicValue::Int(0)
    );
    assert_eq!(
        run("NULL '2024-01-15' TO-DATE DAYS-BETWEEN"),
        ForthicValue::Null
    );
}

#[test]
fn test_classic_subtract_dates_is_gone() {
    // Tombstone: the last scheduled classic drop — DAYS-BETWEEN is a pure
    // rename (same operand order, same sign)
    let mut interp = Interpreter::standard("UTC");
    assert!(interp
        .run("'2024-01-15' TO-DATE '2024-01-25' TO-DATE SUBTRACT-DATES")
        .is_err());
}

// ===== YEAR / MONTH / DAY-OF-WEEK =====

#[test]
fn test_date_components() {
    assert_eq!(run("'2024-01-15' TO-DATE YEAR"), ForthicValue::Int(2024));
    assert_eq!(
        run("'2024-01-15' TO-DATE MONTH"),
        ForthicValue::Int(1),
        "1-based (1=January)"
    );
    assert_eq!(
        run("'2024-01-15' TO-DATE DAY-OF-WEEK"),
        ForthicValue::Int(1),
        "2024-01-15 is a Monday; ISO 1=Mon"
    );
    assert_eq!(
        run("'2024-01-21' TO-DATE DAY-OF-WEEK"),
        ForthicValue::Int(7),
        "Sunday is 7, never 0"
    );
}

#[test]
fn test_date_components_need_a_date() {
    // Strings do NOT coerce (ts duck-types on .year, which strings lack)
    assert_eq!(run("'2024-01-15' YEAR"), ForthicValue::Null);
    assert_eq!(run("NULL MONTH"), ForthicValue::Null);
    assert_eq!(run("42 DAY-OF-WEEK"), ForthicValue::Null);
}

#[test]
fn test_date_components_work_on_datetimes() {
    assert_eq!(run("0 TO-DATETIME YEAR"), ForthicValue::Int(1970));
    assert_eq!(run("0 TO-DATETIME MONTH"), ForthicValue::Int(1));
    assert_eq!(
        run("0 TO-DATETIME DAY-OF-WEEK"),
        ForthicValue::Int(4),
        "epoch was a Thursday"
    );
}

// ===== TO-DATE after ts #35 =====

#[test]
fn test_to_date_takes_written_date_for_no_zone_and_offset_strings() {
    assert_eq!(run("'2024-01-15' TO-DATE"), date(2024, 1, 15));
    assert_eq!(run("'2024-01-15T23:30:00' TO-DATE"), date(2024, 1, 15));
    // Explicit numeric offset: date AS WRITTEN, offset ignored (ts
    // PlainDate.from)
    assert_eq!(
        run("'2024-01-15T23:30:00+09:00' TO-DATE"),
        date(2024, 1, 15)
    );
    // Whitespace trims
    assert_eq!(run("'  2024-01-15  ' TO-DATE"), date(2024, 1, 15));
}

#[test]
fn test_to_date_resolves_z_instants_in_interpreter_timezone() {
    // The #35 rule: a trailing-Z instant is a moment in time; its calendar
    // date depends on the INTERPRETER timezone (never the host's)
    assert_eq!(
        run_tz("Asia/Tokyo", "'2024-01-15T23:30:00Z' TO-DATE"),
        date(2024, 1, 16)
    );
    assert_eq!(
        run_tz("America/Los_Angeles", "'2024-01-15T23:30:00Z' TO-DATE"),
        date(2024, 1, 15)
    );
}

#[test]
fn test_to_date_month_name_forms_and_strictness() {
    assert_eq!(run("'Oct 21, 2020' TO-DATE"), date(2020, 10, 21));
    assert_eq!(run("'October 21, 2020' TO-DATE"), date(2020, 10, 21));
    // Beyond that, no new Date() leniency — sanctioned strict divergence
    assert_eq!(run("'20240115' TO-DATE"), ForthicValue::Null);
    assert_eq!(run("'garbage' TO-DATE"), ForthicValue::Null);
    assert_eq!(
        run("0 TO-DATE"),
        ForthicValue::Null,
        "ts falsy asymmetry kept"
    );
}

// USE-MODULES was cut in Forthic v1.0 in favor of static `# requires:` headers
// and host-registered prefixed modules (see tests/scoping_test.rs).
