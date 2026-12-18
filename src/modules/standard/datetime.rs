// DateTime module for Forthic
//
// Date and time operations using chrono for timezone-aware datetime manipulation.
//
// ## Categories
// - Current: TODAY, NOW
// - Conversion to: >TIME, >DATE, >DATETIME, AT
// - Conversion from: TIME>STR, DATE>STR, DATE>INT
// - Timestamps: >TIMESTAMP, TIMESTAMP>DATETIME
// - Date math: ADD-DAYS, DAYS-BETWEEN
// - Components: YEAR, MONTH (1-based), DAY-OF-WEEK (ISO 1=Mon)
// - Meridiem: AM, PM

use crate::errors::ForthicError;
use crate::literals::ForthicValue;
use crate::module::{register_words, InterpreterContext, Module};
use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveTime, TimeZone, Timelike, Utc};

/// DateTimeModule provides date and time operations
pub struct DateTimeModule {
    module: Module,
}

impl DateTimeModule {
    /// Create a new DateTimeModule
    pub fn new() -> Self {
        let mut module = Module::new("datetime".to_string());

        // Register all words
        Self::register_current_words(&mut module);
        Self::register_conversion_to_words(&mut module);
        Self::register_conversion_from_words(&mut module);
        Self::register_timestamp_words(&mut module);
        Self::register_date_math_words(&mut module);
        Self::register_duration_words(&mut module);
        Self::register_meridiem_words(&mut module);
        Self::register_component_words(&mut module);

        Self { module }
    }

    /// Get the underlying module
    pub fn module(&self) -> &Module {
        &self.module
    }

    /// Get a mutable reference to the underlying module
    pub fn module_mut(&mut self) -> &mut Module {
        &mut self.module
    }

    // ===== Current Date/Time Operations =====

    fn register_current_words(module: &mut Module) {
        register_words!(module, {
            "TODAY" => Self::word_today,
                "( -- date:Date )",
                "Today's date in the interpreter timezone";
            "NOW" => Self::word_now,
                "( -- datetime:DateTime )",
                "Current datetime in the interpreter timezone";
        });
    }

    /// The interpreter's configured timezone (falls back to UTC on an
    /// unparseable name). NOW and TODAY must use the same source, or they
    /// can disagree on what day it is.
    fn context_tz(context: &dyn InterpreterContext) -> chrono_tz::Tz {
        context.get_timezone().parse().unwrap_or(chrono_tz::UTC)
    }

    fn word_today(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let today = Utc::now()
            .with_timezone(&Self::context_tz(context))
            .date_naive();
        context.stack_push(ForthicValue::Date(today));
        Ok(())
    }

    fn word_now(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let now = Utc::now().with_timezone(&Self::context_tz(context));
        context.stack_push(ForthicValue::DateTime(now));
        Ok(())
    }

    // ===== Conversion To Date/Time =====

    fn register_conversion_to_words(module: &mut Module) {
        register_words!(module, {
            "TO-TIME" => Self::word_to_time,
                "( item:any -- time:Time )",
                "Convert string or datetime to a time (null if unparseable)";
            "TO-DATE" => Self::word_to_date,
                "( item:any -- date:Date )",
                "Convert string or datetime to a date (null if unparseable; trailing-Z instants resolve in the interpreter timezone)";
            "TO-DATETIME" => Self::word_to_datetime,
                "( item:any -- datetime:DateTime )",
                "Convert string, epoch seconds, or date to a datetime in the interpreter timezone (null if unparseable)";
            "AT" => Self::word_at,
                "( date:Date time:Time -- datetime:DateTime )",
                "Combine a date and a time into a datetime at that wall clock in the interpreter timezone";
        });
    }

    fn word_to_time(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;

        let result = match val {
            ForthicValue::Time(t) => ForthicValue::Time(t),
            ForthicValue::DateTime(dt) => ForthicValue::Time(dt.time()),
            ForthicValue::String(s) => {
                // Try to parse time string (HH:MM or HH:MM:SS or with AM/PM)
                Self::parse_time_string(&s).unwrap_or(ForthicValue::Null)
            }
            _ => ForthicValue::Null,
        };

        context.stack_push(result);
        Ok(())
    }

    /// `>DATE`: ( value -- date ) — ts #35 contract:
    /// - Date passes through; DateTime takes its OWN timezone's calendar
    ///   date
    /// - ISO date strings, and ISO datetime strings with NO zone or with
    ///   an explicit numeric OFFSET, take the date AS WRITTEN
    /// - a trailing-Z instant resolves in the INTERPRETER's timezone
    ///   (never the host's)
    /// - "Oct 21, 2020"-style month names parse; ts's arbitrary
    ///   new Date() leniency beyond that is NOT reproduced (sanctioned
    ///   strict-parsing divergence)
    /// - anything unparseable (and any non-date/-string value) is NULL
    fn word_to_date(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;

        let result = match val {
            ForthicValue::Date(d) => ForthicValue::Date(d),
            ForthicValue::DateTime(dt) => ForthicValue::Date(dt.date_naive()),
            ForthicValue::String(s) => Self::parse_date_string(s.trim(), Self::context_tz(context))
                .map(ForthicValue::Date)
                .unwrap_or(ForthicValue::Null),
            _ => ForthicValue::Null,
        };

        context.stack_push(result);
        Ok(())
    }

    fn parse_date_string(s: &str, tz: chrono_tz::Tz) -> Option<NaiveDate> {
        // ISO date as written
        if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
            return Some(d);
        }
        // ISO datetime without zone: date as written
        for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M"] {
            if let Ok(ndt) = chrono::NaiveDateTime::parse_from_str(s, fmt) {
                return Some(ndt.date());
            }
        }
        // ISO datetime with a zone: a trailing-Z INSTANT resolves in the
        // interpreter timezone (the #35 rule); an explicit numeric offset
        // takes the date as written (offset ignored — ts PlainDate.from)
        if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
            return if s.ends_with('Z') || s.ends_with('z') {
                Some(dt.with_timezone(&tz).date_naive())
            } else {
                Some(dt.naive_local().date())
            };
        }
        // Month-name forms ("Oct 21, 2020" is test-pinned in ts)
        for fmt in ["%b %d, %Y", "%B %d, %Y"] {
            if let Ok(d) = NaiveDate::parse_from_str(s, fmt) {
                return Some(d);
            }
        }
        None
    }

    /// `>DATETIME`: ( value -- datetime ) — results carry the INTERPRETER
    /// timezone (ts contract, pinned by tests that only pass in LA):
    /// DateTime passes through keeping its OWN zone; Int/Float are epoch
    /// SECONDS; a Date is midnight in the interpreter tz; naive datetime
    /// and date-only strings are wall clocks in the interpreter tz.
    /// Sanctioned divergence for zoned strings: rs reads trailing-Z and
    /// explicit-offset strings as the INSTANTS they denote, resolved into
    /// the interpreter tz — ts nulls Z-strings and silently reinterprets
    /// offset wall-clocks (Temporal accidents inconsistent with its own
    /// `>DATE` #35 rule).
    fn word_to_datetime(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;
        let tz = Self::context_tz(context);

        let result = match val {
            ForthicValue::DateTime(dt) => ForthicValue::DateTime(dt),
            ForthicValue::Int(secs) => Self::epoch_to_datetime(secs as f64, tz),
            ForthicValue::Float(secs) => Self::epoch_to_datetime(secs, tz),
            ForthicValue::Date(d) => {
                Self::wall_clock_in_tz(d.and_hms_opt(0, 0, 0).expect("midnight"), tz)
            }
            ForthicValue::String(s) => {
                Self::parse_datetime_string(s.trim(), tz).unwrap_or(ForthicValue::Null)
            }
            _ => ForthicValue::Null,
        };

        context.stack_push(result);
        Ok(())
    }

    /// Epoch seconds (fractional ok) -> DateTime in the given timezone
    fn epoch_to_datetime(secs: f64, tz: chrono_tz::Tz) -> ForthicValue {
        if !secs.is_finite() {
            return ForthicValue::Null;
        }
        DateTime::from_timestamp_millis((secs * 1000.0).round() as i64)
            .map(|dt| ForthicValue::DateTime(dt.with_timezone(&tz)))
            .unwrap_or(ForthicValue::Null)
    }

    /// A naive wall clock resolved in a timezone. DST overlap picks the
    /// earlier offset; a DST gap shifts forward an hour (approximating
    /// Temporal's 'compatible' disambiguation).
    fn wall_clock_in_tz(naive: chrono::NaiveDateTime, tz: chrono_tz::Tz) -> ForthicValue {
        match tz.from_local_datetime(&naive) {
            chrono::LocalResult::Single(dt) => ForthicValue::DateTime(dt),
            chrono::LocalResult::Ambiguous(first, _) => ForthicValue::DateTime(first),
            chrono::LocalResult::None => tz
                .from_local_datetime(&(naive + Duration::hours(1)))
                .earliest()
                .map(ForthicValue::DateTime)
                .unwrap_or(ForthicValue::Null),
        }
    }

    /// AT: ( date time -- datetime ) — that wall clock in the INTERPRETER
    /// timezone (ts contract; was UTC-hardcoded). A DateTime date operand
    /// contributes its own-timezone calendar date (ts duck-types on
    /// year/month/day).
    fn word_at(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let time = context.stack_pop()?;
        let date = context.stack_pop()?;
        let tz = Self::context_tz(context);

        let date_part = match &date {
            ForthicValue::Date(d) => Some(*d),
            ForthicValue::DateTime(dt) => Some(dt.date_naive()),
            _ => None,
        };
        let result = match (date_part, time) {
            (Some(d), ForthicValue::Time(t)) => Self::wall_clock_in_tz(d.and_time(t), tz),
            _ => ForthicValue::Null,
        };

        context.stack_push(result);
        Ok(())
    }

    // ===== Conversion From Date/Time =====

    fn register_conversion_from_words(module: &mut Module) {
        register_words!(module, {
            "TIME-TO-STRING" => Self::word_time_to_str,
                "( time:Time -- str:string )",
                "Convert time to HH:MM string (empty string for non-times)";
            "DATE-TO-STRING" => Self::word_date_to_str,
                "( date:Date -- str:string )",
                "Convert date to YYYY-MM-DD string (empty string for non-dates)";
            "DATE>INT" => Self::word_date_to_int,
                "( date:Date -- int:number )",
                "Convert date to a YYYYMMDD integer (null for non-dates)";
        });
    }

    fn word_time_to_str(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;

        let result = match val {
            ForthicValue::Time(t) => ForthicValue::String(t.format("%H:%M").to_string()),
            _ => ForthicValue::String(String::new()),
        };

        context.stack_push(result);
        Ok(())
    }

    fn word_date_to_str(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;

        let result = match val {
            ForthicValue::Date(d) => ForthicValue::String(d.format("%Y-%m-%d").to_string()),
            _ => ForthicValue::String(String::new()),
        };

        context.stack_push(result);
        Ok(())
    }

    fn word_date_to_int(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;

        let result = match val {
            ForthicValue::Date(d) => {
                let year = d.year();
                let month = d.month();
                let day = d.day();
                let int_val = year * 10000 + (month as i32) * 100 + day as i32;
                ForthicValue::Int(int_val as i64)
            }
            _ => ForthicValue::Null,
        };

        context.stack_push(result);
        Ok(())
    }

    // ===== Timestamp Operations =====

    fn register_timestamp_words(module: &mut Module) {
        // NOTE: TIMESTAMP>DATETIME resolves in UTC on this branch (see the
        // conversion-to note above)
        register_words!(module, {
            ">TIMESTAMP" => Self::word_to_timestamp,
                "( datetime:DateTime -- timestamp:number )",
                "Convert datetime to Unix timestamp in seconds (null for non-datetimes)";
            "TIMESTAMP>DATETIME" => Self::word_timestamp_to_datetime,
                "( timestamp:number -- datetime:DateTime )",
                "Convert Unix timestamp (seconds, fractional ok) to a datetime in the interpreter timezone";
        });
    }

    fn word_to_timestamp(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;

        let result = match val {
            ForthicValue::DateTime(dt) => ForthicValue::Int(dt.timestamp()),
            _ => ForthicValue::Null,
        };

        context.stack_push(result);
        Ok(())
    }

    /// TIMESTAMP>DATETIME: ( epoch_seconds -- datetime ) — in the
    /// INTERPRETER timezone (ts contract; was UTC-hardcoded). Fractional
    /// seconds accepted; non-numeric is NULL.
    fn word_timestamp_to_datetime(
        context: &mut dyn InterpreterContext,
    ) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;
        let tz = Self::context_tz(context);

        let result = match val {
            ForthicValue::Int(secs) => Self::epoch_to_datetime(secs as f64, tz),
            ForthicValue::Float(secs) => Self::epoch_to_datetime(secs, tz),
            _ => ForthicValue::Null,
        };

        context.stack_push(result);
        Ok(())
    }

    // ===== Date Math Operations =====

    fn register_date_math_words(module: &mut Module) {
        register_words!(module, {
            "ADD-DAYS" => Self::word_add_days,
                "( date:Date num_days:number -- date:Date )",
                "Add days to a date";
            "DAYS-BETWEEN" => Self::word_days_between,
                "( date1:Date date2:Date -- num_days:number )",
                "Get number of days between two dates (date1 - date2)";
        });
    }

    fn word_add_days(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let num_days = context.stack_pop()?;
        let date = context.stack_pop()?;

        let result = match (date, num_days) {
            (ForthicValue::Date(d), ForthicValue::Int(days)) => {
                if let Some(new_date) = d.checked_add_signed(Duration::days(days)) {
                    ForthicValue::Date(new_date)
                } else {
                    ForthicValue::Null
                }
            }
            _ => ForthicValue::Null,
        };

        context.stack_push(result);
        Ok(())
    }

    /// DAYS-BETWEEN: ( date1 date2 -- date1 - date2 in days ) — replaces
    /// classic SUBTRACT-DATES with IDENTICAL semantics (same sign
    /// convention: the top of stack is subtracted from the value beneath).
    /// DateTime operands use their own-timezone calendar date; anything
    /// else is NULL.
    fn word_days_between(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let date2 = context.stack_pop()?;
        let date1 = context.stack_pop()?;

        let result = match (
            Self::as_calendar_date(&date1),
            Self::as_calendar_date(&date2),
        ) {
            (Some(d1), Some(d2)) => ForthicValue::Int(d1.signed_duration_since(d2).num_days()),
            _ => ForthicValue::Null,
        };

        context.stack_push(result);
        Ok(())
    }

    /// The calendar date of a Date or DateTime (in the DateTime's own
    /// timezone — mirrors ts duck typing on .year)
    fn as_calendar_date(val: &ForthicValue) -> Option<NaiveDate> {
        match val {
            ForthicValue::Date(d) => Some(*d),
            ForthicValue::DateTime(dt) => Some(dt.date_naive()),
            _ => None,
        }
    }

    // ===== Duration Words (DAYS, HOURS, MINUTES, SECONDS, AGO) =====

    fn register_duration_words(module: &mut Module) {
        register_words!(module, {
            "DAYS" => Self::word_days,
                "( n:number -- duration:duration )",
                "Create a duration of n days (e.g. 14 DAYS AGO)";
            "HOURS" => Self::word_hours,
                "( n:number -- duration:duration )",
                "Create a duration of n hours";
            "MINUTES" => Self::word_minutes,
                "( n:number -- duration:duration )",
                "Create a duration of n minutes";
            "SECONDS" => Self::word_seconds,
                "( n:number -- duration:duration )",
                "Create a duration of n seconds";
            "AGO" => Self::word_ago,
                "( duration:duration -- datetime:datetime )",
                "Subtract duration from NOW in the interpreter timezone (e.g. 14 DAYS AGO)";
        });
    }

    fn pop_duration_count(
        context: &mut dyn InterpreterContext,
        word: &str,
    ) -> Result<i64, ForthicError> {
        match context.stack_pop()? {
            ForthicValue::Int(n) => Ok(n),
            ForthicValue::Float(f) if f.is_finite() => Ok(f.round() as i64),
            other => Err(ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!("{word} requires a number, got {other:?}"),
                location: None,
                cause: None,
            }),
        }
    }

    fn word_days(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let n = Self::pop_duration_count(context, "DAYS")?;
        context.stack_push(ForthicValue::Duration(chrono::Duration::days(n)));
        Ok(())
    }

    fn word_hours(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let n = Self::pop_duration_count(context, "HOURS")?;
        context.stack_push(ForthicValue::Duration(chrono::Duration::hours(n)));
        Ok(())
    }

    fn word_minutes(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let n = Self::pop_duration_count(context, "MINUTES")?;
        context.stack_push(ForthicValue::Duration(chrono::Duration::minutes(n)));
        Ok(())
    }

    fn word_seconds(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let n = Self::pop_duration_count(context, "SECONDS")?;
        context.stack_push(ForthicValue::Duration(chrono::Duration::seconds(n)));
        Ok(())
    }

    fn word_ago(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let dur = match context.stack_pop()? {
            ForthicValue::Duration(d) => d,
            other => {
                return Err(ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: format!("AGO requires a duration (e.g. 14 DAYS AGO), got {other:?}"),
                    location: None,
                    cause: None,
                })
            }
        };
        let now = Utc::now().with_timezone(&Self::context_tz(context));
        context.stack_push(ForthicValue::DateTime(now - dur));
        Ok(())
    }

    // ===== Meridiem Operations =====

    fn register_meridiem_words(module: &mut Module) {
        register_words!(module, {
            "AM" => Self::word_am,
                "( time:Time -- time:Time )",
                "Convert time to AM (subtract 12 from hour if >= 12); non-times pass through unchanged";
            "PM" => Self::word_pm,
                "( time:Time -- time:Time )",
                "Convert time to PM (add 12 to hour if < 12); non-times pass through unchanged";
        });
    }

    /// AM: ( time -- time ) — force into the morning: hour >= 12 loses 12
    /// (14:30 -> 02:30, 12:00 -> 00:00). Works on Time and DateTime (ts
    /// duck-types on .hour); anything else passes through UNCHANGED (not
    /// NULL — ts returns the input itself).
    fn word_am(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;
        context.stack_push(Self::with_meridiem(val, false));
        Ok(())
    }

    /// PM: ( time -- time ) — force into the afternoon: hour < 12 gains 12
    /// (09:15 -> 21:15, 00:00 -> 12:00). Same pass-through rule as AM.
    fn word_pm(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;
        context.stack_push(Self::with_meridiem(val, true));
        Ok(())
    }

    fn with_meridiem(val: ForthicValue, pm: bool) -> ForthicValue {
        // .then (lazy), not .then_some — hour - 12 must not be evaluated
        // when hour < 12 (u32 underflow)
        let adjust = |hour: u32| -> Option<u32> {
            if pm {
                (hour < 12).then(|| hour + 12)
            } else {
                (hour >= 12).then(|| hour - 12)
            }
        };
        match val {
            ForthicValue::Time(t) => match adjust(t.hour()) {
                Some(h) => ForthicValue::Time(t.with_hour(h).unwrap_or(t)),
                None => ForthicValue::Time(t),
            },
            ForthicValue::DateTime(dt) => match adjust(dt.hour()) {
                Some(h) => ForthicValue::DateTime(dt.with_hour(h).unwrap_or(dt)),
                None => ForthicValue::DateTime(dt),
            },
            other => other, // pass through unchanged
        }
    }

    // ===== Date Components =====

    fn register_component_words(module: &mut Module) {
        register_words!(module, {
            "YEAR" => Self::word_year,
                "( date:Date -- year:number )",
                "Get the calendar year of a date";
            "MONTH" => Self::word_month,
                "( date:Date -- month:number )",
                "Get the calendar month of a date (1=January, 12=December)";
            "DAY-OF-WEEK" => Self::word_day_of_week,
                "( date:Date -- day:number )",
                "Get the day-of-week (1=Monday, 7=Sunday, ISO 8601)";
        });
    }

    /// YEAR: ( date -- year ) — Date or DateTime; anything else NULL
    fn word_year(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;
        let result = match &val {
            ForthicValue::Date(d) => ForthicValue::Int(d.year() as i64),
            ForthicValue::DateTime(dt) => ForthicValue::Int(dt.year() as i64),
            _ => ForthicValue::Null,
        };
        context.stack_push(result);
        Ok(())
    }

    /// MONTH: ( date -- month ) — 1-based (1=January), matching both
    /// Temporal .month and chrono .month()
    fn word_month(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;
        let result = match &val {
            ForthicValue::Date(d) => ForthicValue::Int(d.month() as i64),
            ForthicValue::DateTime(dt) => ForthicValue::Int(dt.month() as i64),
            _ => ForthicValue::Null,
        };
        context.stack_push(result);
        Ok(())
    }

    /// DAY-OF-WEEK: ( date -- day ) — ISO 8601: 1=Monday .. 7=Sunday
    /// (number_from_monday, NOT the 0-based num_days_from_monday)
    fn word_day_of_week(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;
        let result = match &val {
            ForthicValue::Date(d) => ForthicValue::Int(d.weekday().number_from_monday() as i64),
            ForthicValue::DateTime(dt) => {
                ForthicValue::Int(dt.weekday().number_from_monday() as i64)
            }
            _ => ForthicValue::Null,
        };
        context.stack_push(result);
        Ok(())
    }

    // ===== Helper Functions =====

    /// Parse time string (HH:MM, HH:MM:SS, or with AM/PM)
    fn parse_time_string(s: &str) -> Option<ForthicValue> {
        let s = s.trim();

        // Try HH:MM AM/PM format
        if let Some(captures) = regex::Regex::new(r"^(\d{1,2}):(\d{2})\s*(AM|PM)$")
            .ok()?
            .captures(s)
        {
            let hour: u32 = captures.get(1)?.as_str().parse().ok()?;
            let minute: u32 = captures.get(2)?.as_str().parse().ok()?;
            let meridiem = captures.get(3)?.as_str();

            let hour = if meridiem == "PM" && hour < 12 {
                hour + 12
            } else if meridiem == "AM" && hour == 12 {
                0
            } else {
                hour
            };

            return NaiveTime::from_hms_opt(hour, minute, 0).map(ForthicValue::Time);
        }

        // Try standard formats
        NaiveTime::parse_from_str(s, "%H:%M:%S")
            .or_else(|_| NaiveTime::parse_from_str(s, "%H:%M"))
            .ok()
            .map(ForthicValue::Time)
    }

    /// Parse a datetime string against the interpreter timezone: zoned
    /// forms (Z / explicit offset) are instants resolved INTO tz
    /// (sanctioned divergence — see >DATETIME); naive datetime and
    /// date-only forms are wall clocks IN tz.
    fn parse_datetime_string(s: &str, tz: chrono_tz::Tz) -> Option<ForthicValue> {
        if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
            return Some(ForthicValue::DateTime(dt.with_timezone(&tz)));
        }
        for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M"] {
            if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(s, fmt) {
                return Some(Self::wall_clock_in_tz(naive, tz));
            }
        }
        // Date-only: midnight in tz (ts PlainDateTime.from accepts these)
        if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
            return Some(Self::wall_clock_in_tz(d.and_hms_opt(0, 0, 0)?, tz));
        }
        None
    }
}

impl Default for DateTimeModule {
    fn default() -> Self {
        Self::new()
    }
}
