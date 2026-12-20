//! Boolean module for Forthic
//!
//! Provides comparison, logic, and membership operations for boolean values and conditions.
//!
//! ## Categories
//! - Comparison: ==, !=, <, <=, >, >=
//! - Logic: OR, AND, NOT, XOR, NAND
//! - Membership: CONTAINS?, ANY, ALL, ANY?, ALL?
//! - Conversion: >BOOL

use crate::errors::ForthicError;
use crate::literals::ForthicValue;
use crate::module::{register_words, InterpreterContext, Module};
use crate::policy::{WordMetadata, WordProperties};

/// BooleanModule provides comparison and logic operations
pub struct BooleanModule {
    module: Module,
}

impl BooleanModule {
    /// Create a new BooleanModule
    pub fn new() -> Self {
        let mut module = Module::new("boolean".to_string());

        // Register all words
        Self::register_comparison_words(&mut module);
        Self::register_logic_words(&mut module);
        Self::register_membership_words(&mut module);
        Self::register_conversion_words(&mut module);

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

    // ===== Comparison Operations =====

    fn register_comparison_words(module: &mut Module) {
        register_words!(module, {
            "==" => Self::word_equals,
                "( a:any b:any -- equal:boolean )",
                "Test equality";
            "!=" => Self::word_not_equals,
                "( a:any b:any -- not_equal:boolean )",
                "Test inequality";
            "<" => Self::word_less_than,
                "( a:any b:any -- less_than:boolean )",
                "Less than";
            "<=" => Self::word_less_than_or_equal,
                "( a:any b:any -- less_equal:boolean )",
                "Less than or equal";
            ">" => Self::word_greater_than,
                "( a:any b:any -- greater_than:boolean )",
                "Greater than";
            ">=" => Self::word_greater_than_or_equal,
                "( a:any b:any -- greater_equal:boolean )",
                "Greater than or equal";
        });
    }

    fn word_equals(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let b = context.stack_pop()?;
        let a = context.stack_pop()?;
        context.stack_push(ForthicValue::Bool(Self::values_equal(&a, &b)));
        Ok(())
    }

    fn word_not_equals(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let b = context.stack_pop()?;
        let a = context.stack_pop()?;
        context.stack_push(ForthicValue::Bool(!Self::values_equal(&a, &b)));
        Ok(())
    }

    fn word_less_than(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let b = context.stack_pop()?;
        let a = context.stack_pop()?;

        let result = match (&a, &b) {
            (ForthicValue::Int(av), ForthicValue::Int(bv)) => *av < *bv,
            (ForthicValue::Float(av), ForthicValue::Float(bv)) => *av < *bv,
            (ForthicValue::Int(av), ForthicValue::Float(bv)) => (*av as f64) < *bv,
            (ForthicValue::Float(av), ForthicValue::Int(bv)) => *av < (*bv as f64),
            (ForthicValue::String(av), ForthicValue::String(bv)) => av < bv,
            _ => false,
        };

        context.stack_push(ForthicValue::Bool(result));
        Ok(())
    }

    fn word_less_than_or_equal(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let b = context.stack_pop()?;
        let a = context.stack_pop()?;

        let result = match (&a, &b) {
            (ForthicValue::Int(av), ForthicValue::Int(bv)) => *av <= *bv,
            (ForthicValue::Float(av), ForthicValue::Float(bv)) => *av <= *bv,
            (ForthicValue::Int(av), ForthicValue::Float(bv)) => (*av as f64) <= *bv,
            (ForthicValue::Float(av), ForthicValue::Int(bv)) => *av <= (*bv as f64),
            (ForthicValue::String(av), ForthicValue::String(bv)) => av <= bv,
            _ => Self::values_equal(&a, &b),
        };

        context.stack_push(ForthicValue::Bool(result));
        Ok(())
    }

    fn word_greater_than(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let b = context.stack_pop()?;
        let a = context.stack_pop()?;

        let result = match (&a, &b) {
            (ForthicValue::Int(av), ForthicValue::Int(bv)) => *av > *bv,
            (ForthicValue::Float(av), ForthicValue::Float(bv)) => *av > *bv,
            (ForthicValue::Int(av), ForthicValue::Float(bv)) => (*av as f64) > *bv,
            (ForthicValue::Float(av), ForthicValue::Int(bv)) => *av > (*bv as f64),
            (ForthicValue::String(av), ForthicValue::String(bv)) => av > bv,
            _ => false,
        };

        context.stack_push(ForthicValue::Bool(result));
        Ok(())
    }

    fn word_greater_than_or_equal(
        context: &mut dyn InterpreterContext,
    ) -> Result<(), ForthicError> {
        let b = context.stack_pop()?;
        let a = context.stack_pop()?;

        let result = match (&a, &b) {
            (ForthicValue::Int(av), ForthicValue::Int(bv)) => *av >= *bv,
            (ForthicValue::Float(av), ForthicValue::Float(bv)) => *av >= *bv,
            (ForthicValue::Int(av), ForthicValue::Float(bv)) => (*av as f64) >= *bv,
            (ForthicValue::Float(av), ForthicValue::Int(bv)) => *av >= (*bv as f64),
            (ForthicValue::String(av), ForthicValue::String(bv)) => av >= bv,
            _ => Self::values_equal(&a, &b),
        };

        context.stack_push(ForthicValue::Bool(result));
        Ok(())
    }

    // ===== Logic Operations =====

    fn register_logic_words(module: &mut Module) {
        register_words!(module, {
            "OR" => Self::word_or,
                "( a:boolean b:boolean -- result:boolean )",
                "Logical OR of two values (truthiness-coerced); an array operand errors — use ANY?";
            "AND" => Self::word_and,
                "( a:boolean b:boolean -- result:boolean )",
                "Logical AND of two values (truthiness-coerced); an array operand errors — use ALL?";
            "NOT" => Self::word_not,
                "( bool:boolean -- result:boolean )",
                "Logical NOT",
                WordMetadata {
                    properties: WordProperties::pure().with_inverse("NOT"),
                    ..WordMetadata::default()
                };
        });
    }

    /// OR: ( a b -- bool ) — strictly two operands; an ARRAY operand is an
    /// error pointing at ANY? (ts contract — the old rs array-collapse form
    /// silently changed arity). Non-boolean operands coerce by truthiness
    /// and the result is always a Bool (ts returns a raw operand there — a
    /// JS || accident; sanctioned divergence).
    fn word_or(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let b = context.stack_pop()?;
        let a = context.stack_pop()?;
        if matches!(a, ForthicValue::Array(_)) || matches!(b, ForthicValue::Array(_)) {
            return Err(ForthicError::InvalidOperation {
                forthic: String::new(),
                message: "OR takes two values. For an array of booleans, use ANY?.".to_string(),
                location: None,
                cause: None,
            });
        }
        let result = Self::is_truthy(&a) || Self::is_truthy(&b);
        context.stack_push(ForthicValue::Bool(result));
        Ok(())
    }

    /// AND: ( a b -- bool ) — see OR; arrays error toward ALL?
    fn word_and(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let b = context.stack_pop()?;
        let a = context.stack_pop()?;
        if matches!(a, ForthicValue::Array(_)) || matches!(b, ForthicValue::Array(_)) {
            return Err(ForthicError::InvalidOperation {
                forthic: String::new(),
                message: "AND takes two values. For an array of booleans, use ALL?.".to_string(),
                location: None,
                cause: None,
            });
        }
        let result = Self::is_truthy(&a) && Self::is_truthy(&b);
        context.stack_push(ForthicValue::Bool(result));
        Ok(())
    }

    fn word_not(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;
        context.stack_push(ForthicValue::Bool(!Self::is_truthy(&val)));
        Ok(())
    }

    // ===== Membership Operations =====

    fn register_membership_words(module: &mut Module) {
        // CONTAINS? is haystack-first; it replaces the classic item-first
        // IN, dropped per the no-aliases decision
        register_words!(module, {
            "CONTAINS?" => Self::word_contains_q,
                "( haystack:any needle:any -- bool:boolean )",
                "Polymorphic membership (container-first; e.g. [1 2] 2 CONTAINS? / { .a 1 } \"a\" CONTAINS?): array element, record key presence (even if null), or string substring.";
            "ANY?" => Self::word_any_q,
                "( bools:boolean[] -- result:boolean )",
                "Returns true if any element of the array is truthy. False for empty array.";
            "ALL?" => Self::word_all_q,
                "( bools:boolean[] -- result:boolean )",
                "Returns true if all elements of the array are truthy. True for empty array.";
        });
    }

    /// CONTAINS?: ( haystack needle -- bool ) — polymorphic container-first check:
    /// - Array: structural element membership
    /// - Record: key presence (even when value is null)
    /// - String: substring match
    fn word_contains_q(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let needle = context.stack_pop()?;
        let haystack = context.stack_pop()?;
        let result = match haystack {
            ForthicValue::Array(arr) => arr.iter().any(|v| Self::values_equal(v, &needle)),
            ForthicValue::Record(rec) => {
                let key = match &needle {
                    ForthicValue::String(s) | ForthicValue::DotSymbol(s) => Some(s.clone()),
                    ForthicValue::Int(i) => Some(i.to_string()),
                    ForthicValue::Float(f) => Some(f.to_string()),
                    ForthicValue::Bool(b) => Some(b.to_string()),
                    _ => None,
                };
                key.map(|k| rec.contains_key(&k)).unwrap_or(false)
            }
            ForthicValue::String(s) => match &needle {
                ForthicValue::String(sub) | ForthicValue::DotSymbol(sub) => {
                    s.contains(sub.as_str())
                }
                _ => false,
            },
            _ => false,
        };
        context.stack_push(ForthicValue::Bool(result));
        Ok(())
    }

    /// ANY?: ( bools:any[] -- bool ) — any element truthy; false on empty
    fn word_any_q(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let items = Self::require_array(context, "ANY?")?;
        let result = items.iter().any(Self::is_truthy);
        context.stack_push(ForthicValue::Bool(result));
        Ok(())
    }

    /// ALL?: ( bools:any[] -- bool ) — all elements truthy; true on empty
    fn word_all_q(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let items = Self::require_array(context, "ALL?")?;
        let result = items.iter().all(Self::is_truthy);
        context.stack_push(ForthicValue::Bool(result));
        Ok(())
    }

    fn require_array(
        context: &mut dyn InterpreterContext,
        word: &str,
    ) -> Result<Vec<ForthicValue>, ForthicError> {
        match context.stack_pop()? {
            ForthicValue::Array(arr) => Ok(arr),
            other => Err(ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!("{word} requires an array of booleans (got {other:?})"),
                location: None,
                cause: None,
            }),
        }
    }

    // ===== Conversion Operations =====

    fn register_conversion_words(module: &mut Module) {
        register_words!(module, {
            "TO-BOOL" => Self::word_to_bool,
                "( a:any -- bool:boolean )",
                "Convert to boolean (JavaScript truthiness: empty arrays are truthy, NaN is falsy)";
        });
    }

    fn word_to_bool(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;
        context.stack_push(ForthicValue::Bool(Self::is_truthy(&val)));
        Ok(())
    }

    // ===== Helper Functions =====

    /// Check if two values are equal
    pub(crate) fn values_equal(a: &ForthicValue, b: &ForthicValue) -> bool {
        match (a, b) {
            (ForthicValue::Null, ForthicValue::Null) => true,
            (ForthicValue::Bool(av), ForthicValue::Bool(bv)) => av == bv,
            (ForthicValue::Int(av), ForthicValue::Int(bv)) => av == bv,
            (ForthicValue::Float(av), ForthicValue::Float(bv)) => av == bv,
            (ForthicValue::Int(av), ForthicValue::Float(bv)) => (*av as f64) == *bv,
            (ForthicValue::Float(av), ForthicValue::Int(bv)) => *av == (*bv as f64),
            (ForthicValue::String(av), ForthicValue::String(bv)) => av == bv,
            (ForthicValue::Array(av), ForthicValue::Array(bv)) => {
                if av.len() != bv.len() {
                    return false;
                }
                av.iter()
                    .zip(bv.iter())
                    .all(|(a, b)| Self::values_equal(a, b))
            }
            (ForthicValue::Date(av), ForthicValue::Date(bv)) => av == bv,
            (ForthicValue::Time(av), ForthicValue::Time(bv)) => av == bv,
            // ts compares Temporal values by ISO string, which includes the
            // timezone annotation — the same instant in different timezones
            // is NOT equal. chrono's == compares instants only, so the
            // timezone check is required for parity.
            (ForthicValue::DateTime(av), ForthicValue::DateTime(bv)) => {
                av == bv && av.timezone().name() == bv.timezone().name()
            }
            (ForthicValue::Record(av), ForthicValue::Record(bv)) => {
                av.len() == bv.len()
                    && av
                        .iter()
                        .all(|(k, v)| bv.get(k).is_some_and(|bv2| Self::values_equal(v, bv2)))
            }
            _ => false,
        }
    }

    /// Check if a value is truthy (JavaScript-style truthiness)
    fn is_truthy(val: &ForthicValue) -> bool {
        // JS truthiness lives on ForthicValue (shared with IF/WHEN in core).
        // Note two fixes vs the old local copy: empty arrays are TRUTHY
        // (JS Boolean([]) === true) and NaN is falsy.
        val.is_truthy()
    }
}

impl Default for BooleanModule {
    fn default() -> Self {
        Self::new()
    }
}
