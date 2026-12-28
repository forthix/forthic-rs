//! Literal parsing for the Forthic interpreter
//!
//! This module provides literal parsing functions that convert string tokens into typed values.
//! These handlers are used by the Forthic interpreter to recognize and parse different literal types.
//!
//! Built-in literal types:
//! - Boolean: TRUE, FALSE
//! - Integer: 42, -10, 0
//! - Float: 3.14, -2.5, 0.0
//! - Time: 9:00, 11:30 PM, 22:15
//! - Date: 2020-06-05, YYYY-MM-DD (with wildcards)
//! - ZonedDateTime: ISO 8601 timestamps with timezone support

use crate::errors::CodeLocation;
use crate::module::Word;
use crate::policy::{CapabilitySet, WordProperties};
use crate::word_options::WordOptions;
use chrono::{Datelike, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use indexmap::IndexMap;
use regex::Regex;
use std::fmt;
use std::sync::Arc;

/// Statically compiled code block `( ... )` with optional captured lexical `.vars` frame.
#[derive(Clone)]
pub struct CompiledBlock {
    pub words: Vec<Arc<dyn Word>>,
    pub locations: Vec<Option<CodeLocation>>,
    pub captured_vars: Option<IndexMap<String, ForthicValue>>,
}

impl CompiledBlock {
    pub fn new(words: Vec<Arc<dyn Word>>, locations: Vec<Option<CodeLocation>>) -> Self {
        Self {
            words,
            locations,
            captured_vars: None,
        }
    }

    pub fn with_captured_vars(mut self, vars: IndexMap<String, ForthicValue>) -> Self {
        self.captured_vars = Some(vars);
        self
    }

    /// Functorial capability union of all words inside this block.
    pub fn capabilities(&self) -> CapabilitySet {
        self.words.iter().fold(CapabilitySet::empty(), |acc, w| {
            acc.union(&w.capabilities())
        })
    }

    /// Functorial property composition of all words inside this block.
    pub fn properties(&self) -> WordProperties {
        self.words
            .iter()
            .fold(WordProperties::pure().with_idempotent(true), |acc, w| {
                acc.compose(&w.properties())
            })
    }
}

impl fmt::Debug for CompiledBlock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.words.iter().map(|w| w.name()).collect();
        f.debug_struct("CompiledBlock")
            .field("words", &names)
            .field("has_captured_vars", &self.captured_vars.is_some())
            .finish()
    }
}

impl PartialEq for CompiledBlock {
    fn eq(&self, other: &Self) -> bool {
        self.words.len() == other.words.len()
            && self
                .words
                .iter()
                .zip(other.words.iter())
                .all(|(a, b)| a.name() == b.name())
            && self.captured_vars == other.captured_vars
    }
}

/// Core value type for Forthic
#[derive(Debug, Clone, PartialEq)]
pub enum ForthicValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    /// Dot-symbol token (`.name`), preserved on the raw stack for record
    /// literal keys and `STORE`/`LOAD`, and unwrapped to `String` by normal `stack_pop()`.
    DotSymbol(String),
    Array(Vec<ForthicValue>),
    /// Records preserve key insertion order (IndexMap), matching JS object
    /// semantics — the record words (NTH, TAKE, KEYS, ...) depend on it.
    /// Note IndexMap equality is order-insensitive, like the old HashMap.
    Record(IndexMap<String, ForthicValue>),
    Date(NaiveDate),
    Time(NaiveTime),
    DateTime(chrono::DateTime<Tz>),
    Duration(chrono::Duration),
    Block(CompiledBlock),
    WordOptions(WordOptions),
    /// Marker for array construction (used internally by interpreter)
    StartArrayMarker,
    /// Marker for record literal construction (used internally by interpreter)
    StartRecordMarker,
}

impl ForthicValue {
    /// Check if value is null
    pub fn is_null(&self) -> bool {
        matches!(self, ForthicValue::Null)
    }

    /// JS-style truthiness (the cross-runtime contract for IF, WHEN, ANY?,
    /// ALL?, >BOOL): null/false/0/NaN/"" are falsy; EVERYTHING else is
    /// truthy — including empty arrays and records, exactly like JS
    /// Boolean([]) === true
    pub fn is_truthy(&self) -> bool {
        match self {
            ForthicValue::Null => false,
            ForthicValue::Bool(b) => *b,
            ForthicValue::Int(i) => *i != 0,
            // JS: Boolean(NaN) === false
            ForthicValue::Float(f) => *f != 0.0 && !f.is_nan(),
            ForthicValue::String(s) | ForthicValue::DotSymbol(s) => !s.is_empty(),
            _ => true,
        }
    }

    /// Unwrap `DotSymbol(s)` into `String(s)`, leaving all other variants unchanged.
    pub fn unwrap_dot_symbol(self) -> Self {
        match self {
            ForthicValue::DotSymbol(s) => ForthicValue::String(s),
            other => other,
        }
    }

    /// Convert to string if possible
    pub fn as_string(&self) -> Option<&str> {
        match self {
            ForthicValue::String(s) | ForthicValue::DotSymbol(s) => Some(s),
            _ => None,
        }
    }

    /// Convert to integer if possible
    pub fn as_int(&self) -> Option<i64> {
        match self {
            ForthicValue::Int(i) => Some(*i),
            _ => None,
        }
    }

    /// Convert to float if possible
    pub fn as_float(&self) -> Option<f64> {
        match self {
            ForthicValue::Float(f) => Some(*f),
            _ => None,
        }
    }

    /// Convert to bool if possible
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            ForthicValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Convert a `ForthicValue` into a `serde_json::Value` for host modules,
    /// CLI/MCP serialization, and receipts.
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            ForthicValue::Null => serde_json::Value::Null,
            ForthicValue::Bool(b) => serde_json::Value::Bool(*b),
            ForthicValue::Int(i) => serde_json::json!(i),
            ForthicValue::Float(f) => serde_json::json!(f),
            ForthicValue::String(s) | ForthicValue::DotSymbol(s) => {
                serde_json::Value::String(s.clone())
            }
            ForthicValue::Array(items) => {
                serde_json::Value::Array(items.iter().map(ForthicValue::to_json).collect())
            }
            ForthicValue::Record(map) => {
                let mut obj = serde_json::Map::new();
                for (k, v) in map {
                    obj.insert(k.clone(), v.to_json());
                }
                serde_json::Value::Object(obj)
            }
            ForthicValue::Date(d) => serde_json::Value::String(d.format("%Y-%m-%d").to_string()),
            ForthicValue::Time(t) => serde_json::Value::String(t.format("%H:%M:%S").to_string()),
            ForthicValue::DateTime(dt) => serde_json::Value::String(dt.to_rfc3339()),
            ForthicValue::Duration(d) => {
                serde_json::Value::String(format!("{}s", d.num_seconds()))
            }
            ForthicValue::Block(_)
            | ForthicValue::WordOptions(_)
            | ForthicValue::StartArrayMarker
            | ForthicValue::StartRecordMarker => serde_json::Value::Null,
        }
    }
}

/// Literal handler function type
///
/// Takes a string and returns a parsed ForthicValue or None if can't parse.
/// Uses Box<dyn Fn> to support both regular functions and closures (e.g., from factory functions).
pub type LiteralHandler = Box<dyn Fn(&str) -> Option<ForthicValue>>;

/// Parse boolean literals: TRUE, FALSE
///
/// # Examples
///
/// ```
/// use forthic::literals::to_bool;
///
/// assert!(to_bool("TRUE").is_some());
/// assert!(to_bool("FALSE").is_some());
/// assert!(to_bool("true").is_none());
/// ```
pub fn to_bool(s: &str) -> Option<ForthicValue> {
    match s {
        "TRUE" => Some(ForthicValue::Bool(true)),
        "FALSE" => Some(ForthicValue::Bool(false)),
        _ => None,
    }
}

/// Parse float literals: 3.14, -2.5, 0.0
///
/// Must contain a decimal point to be recognized as a float.
///
/// # Examples
///
/// ```
/// use forthic::literals::to_float;
///
/// assert!(to_float("3.14").is_some());
/// assert!(to_float("-2.5").is_some());
/// assert!(to_float("42").is_none()); // No decimal point
/// ```
pub fn to_float(s: &str) -> Option<ForthicValue> {
    // Must contain a decimal point
    if !s.contains('.') {
        return None;
    }

    s.parse::<f64>().ok().map(ForthicValue::Float)
}

/// Parse integer literals: 42, -10, 0
///
/// Must not contain a decimal point.
///
/// # Examples
///
/// ```
/// use forthic::literals::to_int;
///
/// assert!(to_int("42").is_some());
/// assert!(to_int("-10").is_some());
/// assert!(to_int("3.14").is_none()); // Has decimal point
/// ```
pub fn to_int(s: &str) -> Option<ForthicValue> {
    // Must not contain a decimal point
    if s.contains('.') {
        return None;
    }

    // Parse the integer
    let result = s.parse::<i64>().ok()?;

    // Verify it's actually an integer string (not "42abc")
    if result.to_string() != s {
        return None;
    }

    Some(ForthicValue::Int(result))
}

/// Parse time literals: 9:00, 11:30 PM, 22:15
///
/// Supports both 24-hour format and 12-hour format with AM/PM.
///
/// # Examples
///
/// ```
/// use forthic::literals::to_time;
///
/// assert!(to_time("14:30").is_some());
/// assert!(to_time("2:30 PM").is_some());
/// assert!(to_time("11:30 AM").is_some());
/// ```
pub fn to_time(s: &str) -> Option<ForthicValue> {
    // Regex: HH:MM or H:MM with optional AM/PM
    let re = Regex::new(r"^(\d{1,2}):(\d{2})(?:\s*(AM|PM))?$").ok()?;
    let caps = re.captures(s)?;

    let mut hours = caps.get(1)?.as_str().parse::<u32>().ok()?;
    let minutes = caps.get(2)?.as_str().parse::<u32>().ok()?;
    let meridiem = caps.get(3).map(|m| m.as_str());

    // Adjust for AM/PM
    if let Some(m) = meridiem {
        match m {
            "PM" => {
                if hours < 12 {
                    hours += 12;
                }
            }
            "AM" => {
                if hours == 12 {
                    hours = 0;
                } else if hours > 12 {
                    // Handle invalid cases like "22:15 AM"
                    hours -= 12;
                }
            }
            _ => {}
        }
    }

    // Validate hours and minutes
    if hours > 23 || minutes >= 60 {
        return None;
    }

    NaiveTime::from_hms_opt(hours, minutes, 0).map(ForthicValue::Time)
}

/// Create a date literal parser with timezone support
///
/// Parses dates in format: YYYY-MM-DD
/// Supports wildcards: YYYY, MM, DD which use current values from the timezone
///
/// # Arguments
///
/// * `timezone` - Timezone to use for wildcard resolution
///
/// # Examples
///
/// ```
/// use forthic::literals::to_literal_date;
///
/// let parser = to_literal_date("UTC");
/// assert!(parser("2023-12-25").is_some());
/// assert!(parser("YYYY-12-25").is_some()); // Uses current year
/// ```
pub fn to_literal_date(timezone: &str) -> impl Fn(&str) -> Option<ForthicValue> {
    let timezone = timezone.to_string(); // Own the timezone
    move |s: &str| {
        // Regex: YYYY-MM-DD or wildcards
        let re = Regex::new(r"^(\d{4}|YYYY)-(\d{2}|MM)-(\d{2}|DD)$").ok()?;
        let caps = re.captures(s)?;

        // Get current date in the timezone for wildcard substitution
        let tz: Tz = timezone.parse().ok()?;
        let now = Utc::now().with_timezone(&tz);

        // Parse components with wildcard support
        let year = match caps.get(1)?.as_str() {
            "YYYY" => now.year(),
            y => y.parse::<i32>().ok()?,
        };

        let month = match caps.get(2)?.as_str() {
            "MM" => now.month(),
            m => m.parse::<u32>().ok()?,
        };

        let day = match caps.get(3)?.as_str() {
            "DD" => now.day(),
            d => d.parse::<u32>().ok()?,
        };

        NaiveDate::from_ymd_opt(year, month, day).map(ForthicValue::Date)
    }
}

/// Create a zoned datetime literal parser with timezone support
///
/// Parses ISO 8601 datetime strings with IANA timezone bracket notation:
/// - With UTC: 2025-05-24T10:15:00Z
/// - With offset: 2025-05-24T10:15:00-05:00
/// - Without timezone: 2025-05-24T10:15:00 (uses provided timezone)
/// - IANA bracket notation: 2025-05-20T08:00:00[America/Los_Angeles]
/// - Offset + IANA: 2025-05-20T08:00:00-07:00[America/Los_Angeles]
/// - UTC + bracket: 2025-05-20T08:00:00Z[UTC]
///
/// # Arguments
///
/// * `timezone` - Default timezone to use if not specified in string
///
/// # Examples
///
/// ```
/// use forthic::literals::to_zoned_datetime;
///
/// let parser = to_zoned_datetime("America/Los_Angeles");
/// assert!(parser("2023-12-25T14:30:00Z").is_some());
/// assert!(parser("2023-12-25T14:30:00-08:00").is_some());
/// assert!(parser("2023-12-25T14:30:00[America/Los_Angeles]").is_some());
/// ```
pub fn to_zoned_datetime(default_timezone: &str) -> impl Fn(&str) -> Option<ForthicValue> {
    let default_timezone = default_timezone.to_string(); // Own the timezone
    move |s: &str| {
        // Must have 'T' separator for datetime
        if !s.contains('T') {
            return None;
        }

        // Extract IANA timezone from brackets if present
        let bracket_re = Regex::new(r"\[([^\]]+)\]$").ok()?;
        if let Some(captures) = bracket_re.captures(s) {
            // Extract timezone name from brackets
            let tz_name = captures.get(1)?.as_str();

            // Validate timezone identifier
            let tz: Tz = tz_name.parse().ok()?;

            // Extract datetime string (before bracket)
            let datetime_str = &s[0..captures.get(0)?.start()];

            // Handle Z suffix - convert to +00:00 for parsing
            let datetime_str = match datetime_str.strip_suffix('Z') {
                Some(without_z) => format!("{without_z}+00:00"),
                None => datetime_str.to_string(),
            };

            // Parse datetime (may have offset)
            // Try with offset first
            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&datetime_str) {
                // Convert to specified timezone
                return Some(ForthicValue::DateTime(dt.with_timezone(&tz)));
            }

            // Try simple format without offset - parse in the target timezone
            if let Ok(naive_dt) =
                chrono::NaiveDateTime::parse_from_str(&datetime_str, "%Y-%m-%dT%H:%M:%S")
            {
                return tz
                    .from_local_datetime(&naive_dt)
                    .earliest()
                    .map(ForthicValue::DateTime);
            }

            return None;
        }

        // No brackets - handle as before
        let tz: Tz = default_timezone.parse().ok()?;

        // Handle explicit UTC (Z suffix) - preserve as UTC
        if s.ends_with('Z') {
            let dt = chrono::DateTime::parse_from_rfc3339(s).ok()?;
            let utc_tz: Tz = "UTC".parse().ok()?;
            return Some(ForthicValue::DateTime(dt.with_timezone(&utc_tz)));
        }

        // Handle explicit timezone offset (+05:00, -05:00) - convert to default timezone
        let offset_re = Regex::new(r"[+-]\d{2}:\d{2}$").ok()?;
        if offset_re.is_match(s) {
            let dt = chrono::DateTime::parse_from_rfc3339(s).ok()?;
            return Some(ForthicValue::DateTime(dt.with_timezone(&tz)));
        }

        // No timezone specified, use interpreter's timezone
        // Parse as NaiveDateTime first
        let naive_dt = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok()?;

        // Convert to timezone-aware DateTime
        // Use earliest option in case of DST ambiguity
        tz.from_local_datetime(&naive_dt)
            .earliest()
            .map(ForthicValue::DateTime)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    #[test]
    fn test_to_bool() {
        assert_eq!(to_bool("TRUE"), Some(ForthicValue::Bool(true)));
        assert_eq!(to_bool("FALSE"), Some(ForthicValue::Bool(false)));
        assert_eq!(to_bool("true"), None);
        assert_eq!(to_bool("false"), None);
        assert_eq!(to_bool("True"), None);
    }

    #[test]
    fn test_to_int() {
        assert_eq!(to_int("42"), Some(ForthicValue::Int(42)));
        assert_eq!(to_int("-10"), Some(ForthicValue::Int(-10)));
        assert_eq!(to_int("0"), Some(ForthicValue::Int(0)));
        assert_eq!(to_int("3.25"), None); // Has decimal
        assert_eq!(to_int("42abc"), None); // Invalid
        assert_eq!(to_int("abc"), None);
    }

    #[test]
    fn test_to_float() {
        assert_eq!(to_float("3.25"), Some(ForthicValue::Float(3.25)));
        assert_eq!(to_float("-2.5"), Some(ForthicValue::Float(-2.5)));
        assert_eq!(to_float("0.0"), Some(ForthicValue::Float(0.0)));
        assert_eq!(to_float("42"), None); // No decimal
        assert_eq!(to_float("abc.def"), None); // Invalid
    }

    #[test]
    fn test_to_time_24hour() {
        let time = to_time("14:30").unwrap();
        if let ForthicValue::Time(t) = time {
            assert_eq!(t.hour(), 14);
            assert_eq!(t.minute(), 30);
        } else {
            panic!("Expected Time");
        }
    }

    #[test]
    fn test_to_time_12hour_pm() {
        let time = to_time("2:30 PM").unwrap();
        if let ForthicValue::Time(t) = time {
            assert_eq!(t.hour(), 14); // 2 PM = 14:00
            assert_eq!(t.minute(), 30);
        } else {
            panic!("Expected Time");
        }
    }

    #[test]
    fn test_to_time_12hour_am() {
        let time = to_time("11:30 AM").unwrap();
        if let ForthicValue::Time(t) = time {
            assert_eq!(t.hour(), 11);
            assert_eq!(t.minute(), 30);
        } else {
            panic!("Expected Time");
        }
    }

    #[test]
    fn test_to_time_midnight() {
        let time = to_time("12:00 AM").unwrap();
        if let ForthicValue::Time(t) = time {
            assert_eq!(t.hour(), 0); // 12 AM = 00:00
            assert_eq!(t.minute(), 0);
        } else {
            panic!("Expected Time");
        }
    }

    #[test]
    fn test_to_time_noon() {
        let time = to_time("12:00 PM").unwrap();
        if let ForthicValue::Time(t) = time {
            assert_eq!(t.hour(), 12); // 12 PM = 12:00
            assert_eq!(t.minute(), 0);
        } else {
            panic!("Expected Time");
        }
    }

    #[test]
    fn test_to_time_invalid() {
        assert!(to_time("25:00").is_none()); // Invalid hour
        assert!(to_time("12:60").is_none()); // Invalid minute
        assert!(to_time("abc").is_none()); // Not a time
        assert!(to_time("12:30:45").is_none()); // Has seconds (not supported)
    }

    #[test]
    fn test_to_literal_date() {
        let parser = to_literal_date("UTC");

        let date = parser("2023-12-25").unwrap();
        if let ForthicValue::Date(d) = date {
            assert_eq!(d.year(), 2023);
            assert_eq!(d.month(), 12);
            assert_eq!(d.day(), 25);
        } else {
            panic!("Expected Date");
        }
    }

    #[test]
    fn test_to_literal_date_with_wildcards() {
        let parser = to_literal_date("UTC");

        // YYYY-12-25 should use current year
        let date = parser("YYYY-12-25");
        assert!(date.is_some());
        if let Some(ForthicValue::Date(d)) = date {
            assert_eq!(d.month(), 12);
            assert_eq!(d.day(), 25);
            // Year should be current year
        }

        // 2023-MM-25 should use current month
        let date = parser("2023-MM-25");
        assert!(date.is_some());

        // 2023-12-DD should use current day
        let date = parser("2023-12-DD");
        assert!(date.is_some());
    }

    #[test]
    fn test_to_literal_date_invalid() {
        let parser = to_literal_date("UTC");

        assert!(parser("invalid").is_none());
        assert!(parser("2023-13-01").is_none()); // Invalid month
        assert!(parser("2023-12-32").is_none()); // Invalid day
        assert!(parser("23-12-25").is_none()); // Wrong format
    }

    #[test]
    fn test_to_zoned_datetime_utc() {
        let parser = to_zoned_datetime("UTC");

        let dt = parser("2023-12-25T14:30:00Z").unwrap();
        if let ForthicValue::DateTime(d) = dt {
            assert_eq!(d.year(), 2023);
            assert_eq!(d.month(), 12);
            assert_eq!(d.day(), 25);
            assert_eq!(d.hour(), 14);
            assert_eq!(d.minute(), 30);
        } else {
            panic!("Expected DateTime");
        }
    }

    #[test]
    fn test_to_zoned_datetime_with_offset() {
        let parser = to_zoned_datetime("UTC");

        let dt = parser("2023-12-25T14:30:00-08:00");
        assert!(dt.is_some());
    }

    #[test]
    fn test_to_zoned_datetime_no_timezone() {
        let parser = to_zoned_datetime("America/Los_Angeles");

        let dt = parser("2023-12-25T14:30:00").unwrap();
        if let ForthicValue::DateTime(d) = dt {
            assert_eq!(d.year(), 2023);
            assert_eq!(d.month(), 12);
            assert_eq!(d.day(), 25);
            assert_eq!(d.hour(), 14);
            assert_eq!(d.minute(), 30);
        } else {
            panic!("Expected DateTime");
        }
    }

    #[test]
    fn test_to_zoned_datetime_invalid() {
        let parser = to_zoned_datetime("UTC");

        assert!(parser("invalid").is_none());
        assert!(parser("2023-12-25").is_none()); // No time component
        assert!(parser("not-a-datetime").is_none());
    }

    #[test]
    fn test_forthic_value_type_checks() {
        assert!(ForthicValue::Null.is_null());
        assert!(!ForthicValue::Bool(true).is_null());

        let val = ForthicValue::Int(42);
        assert_eq!(val.as_int(), Some(42));
        assert_eq!(val.as_float(), None);

        let val = ForthicValue::String("hello".to_string());
        assert_eq!(val.as_string(), Some("hello"));
        assert_eq!(val.as_int(), None);
    }
}
