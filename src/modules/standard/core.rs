// Core module for Forthic
//
// Essential interpreter operations for stack manipulation, variables, and control flow.
//
// ## Categories
// - Stack: DROP, DUP, SWAP
// - Variables: VARIABLES, !, @, !@
// - Control: NOP, NULL, ARRAY?, DEFAULT, DEFAULT-RUN, IF, IF-RUN, WHEN
// - Execution: RUN
// - Predicates: NULL?, EMPTY?, STRING?, NUMBER?, RECORD?
// - Debug: PEEK!, STACK!
// - Errors: TRY, OK?, ERROR?, UNWRAP, UNWRAP-OR (Rust Result semantics:
//   'CODE' TRY UNWRAP is CODE — mirrored with forthic-ts)
// - Options: ~> (converts array to WordOptions)

use crate::errors::ForthicError;
use crate::literals::ForthicValue;
use crate::module::{register_words, InterpreterContext, Module};
use crate::policy::{Capability, CapabilitySet, LiftingMeta, WordMetadata, WordProperties};
use crate::word_options::WordOptions;
use indexmap::IndexMap;

/// Build an `{"ok": payload}` outcome record (TRY / MAP outcomes)
pub(crate) fn ok_outcome(payload: ForthicValue) -> ForthicValue {
    let mut outcome = IndexMap::new();
    outcome.insert("ok".to_string(), payload);
    ForthicValue::Record(outcome)
}

/// Build an `{"error": {message, error_type}}` outcome record. The error
/// info uses the same field names as the JSON-RPC wire ErrorInfo — one
/// error representation everywhere.
pub(crate) fn error_outcome(e: &ForthicError) -> ForthicValue {
    let mut info = IndexMap::new();
    info.insert("message".to_string(), ForthicValue::String(e.to_string()));
    info.insert(
        "error_type".to_string(),
        ForthicValue::String(e.type_name().to_string()),
    );
    let mut outcome = IndexMap::new();
    outcome.insert("error".to_string(), ForthicValue::Record(info));
    ForthicValue::Record(outcome)
}

/// CoreModule provides core interpreter operations
pub struct CoreModule {
    module: Module,
}

/// Resolved INTERPOLATE/PRINT options
struct InterpOptions {
    separator: String,
    null_text: String,
    json: bool,
}

impl CoreModule {
    /// Create a new CoreModule
    pub fn new() -> Self {
        let mut module = Module::new("core".to_string());

        // Register all words
        Self::register_stack_words(&mut module);
        Self::register_variable_words(&mut module);
        Self::register_control_words(&mut module);
        Self::register_error_words(&mut module);
        Self::register_flow_words(&mut module);
        Self::register_predicate_words(&mut module);
        Self::register_output_words(&mut module);
        Self::register_options_words(&mut module);

        Self { module }
    }

    // ===== Output & Interpolation (Batch 4) =====
    //
    // The ONE interpolation grammar (settled with Rino 2026-07-11):
    // `${name}` holes, like ts template literals — but holes are VARIABLE
    // NAMES ONLY, never expressions. Interpolation is injection-safe by
    // construction: rendering a template can never execute words (the same
    // reasoning that made JQ paths data instead of interpolated source).
    // Computation belongs on the stack: `... .total ! "Sum: ${total}"`.

    fn register_output_words(module: &mut Module) {
        register_words!(module, {
            "INTERPOLATE" => Self::word_interpolate,
                "( string:string [options:WordOptions] -- result:string )",
                "Fill ${name} holes from variables (${.name} also works; read-only — a miss renders as null_text and creates nothing). Holes are variable names, never expressions. Escape a literal with \\${. Null template stays null.";
            "PRINT" => Self::word_print,
                "( value:any [options:WordOptions] -- )",
                "Print value to stdout. Strings interpolate ${name} holes first; other values format with the same options. Escape a literal with \\${.",
                WordMetadata {
                    capabilities: CapabilitySet::singleton(Capability::Stdout),
                    properties: WordProperties::impure(),
                    lifting: LiftingMeta::new("Print value to stdout"),
                    ..WordMetadata::default()
                };
        });
    }

    /// Pop a WordOptions value if one sits on top of the stack
    fn pop_word_options(
        context: &mut dyn InterpreterContext,
    ) -> Option<crate::word_options::WordOptions> {
        if matches!(context.stack_peek(), Some(ForthicValue::WordOptions(_))) {
            if let Ok(ForthicValue::WordOptions(options)) = context.stack_pop() {
                return Some(options);
            }
        }
        None
    }

    fn pop_interp_options(context: &mut dyn InterpreterContext) -> InterpOptions {
        let options = Self::pop_word_options(context);
        let mut opts = InterpOptions {
            separator: ", ".to_string(),
            // Template-first default: an unset/NULL hole renders as
            // nothing ("Hello ${name}!" must not say "Hello null!");
            // opt into visible nulls with [.null_text 'null']
            null_text: String::new(),
            json: false,
        };
        if let Some(options) = options {
            if let Some(ForthicValue::String(s)) = options.get("separator") {
                opts.separator = s.clone();
            }
            if let Some(ForthicValue::String(s)) = options.get("null_text") {
                opts.null_text = s.clone();
            }
            if let Some(b) = options.get_bool("json") {
                opts.json = b;
            }
        }
        opts
    }

    /// INTERPOLATE: ( string [options] -- string ) — fill `${name}` holes
    /// from variables (READ-ONLY — a hole never creates a variable, unlike
    /// `@`). The dot is optional (`${.name}` == `${name}`); whitespace in
    /// the body trims; a miss or NULL renders as null_text. `\${` escapes
    /// a literal `${`. A non-name hole body is an ERROR — holes are
    /// variable names, never expressions. Options: separator (", "),
    /// null_text (""), json (FALSE). NULL template stays NULL.
    fn word_interpolate(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let opts = Self::pop_interp_options(context);
        let value = context.stack_pop()?;
        let template = match value {
            ForthicValue::Null => {
                context.stack_push(ForthicValue::Null);
                return Ok(());
            }
            ForthicValue::String(s) => s,
            other => crate::modules::standard::string::StringModule::stringify(&other),
        };
        let result = Self::interpolate_string(context, &template, &opts)?;
        context.stack_push(ForthicValue::String(result));
        Ok(())
    }

    /// PRINT: ( value [options] -- ) — print to stdout, pushing NOTHING.
    /// Strings interpolate `${name}` holes first; other values format via
    /// the same rendering rules. Reaches stdout only — safe under the
    /// jsonrpc transport (HTTP, not stdio).
    fn word_print(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let opts = Self::pop_interp_options(context);
        let value = context.stack_pop()?;
        let result = match &value {
            ForthicValue::String(s) => Self::interpolate_string(context, s, &opts)?,
            other => Self::value_to_string(other, &opts),
        };
        println!("{result}");
        Ok(())
    }

    fn interpolate_string(
        context: &mut dyn InterpreterContext,
        template: &str,
        opts: &InterpOptions,
    ) -> Result<String, ForthicError> {
        // `\${` escapes a literal `${`: swap for a NUL-fenced placeholder
        // so the hole regex can't see it, restore after
        const ESCAPED_HOLE: &str = "\x00ESCAPED_HOLE\x00";
        let escaped = template.replace("\\${", ESCAPED_HOLE);

        let hole = regex::Regex::new(r"\$\{([^{}]*)\}").expect("static regex");
        let mut result = String::new();
        let mut last = 0;
        for caps in hole.captures_iter(&escaped) {
            let whole = caps.get(0).expect("group 0");
            result.push_str(&escaped[last..whole.start()]);
            let name = Self::hole_name(caps.get(1).expect("group 1").as_str())?;
            // READ-ONLY lookup: templates render state, never mutate it —
            // a miss renders as null_text and creates nothing
            let value = context
                .find_variable_value(&name)
                .unwrap_or(ForthicValue::Null);
            result.push_str(&Self::value_to_string(&value, opts));
            last = whole.end();
        }
        result.push_str(&escaped[last..]);
        Ok(result.replace(ESCAPED_HOLE, "${"))
    }

    /// Validate a hole body into a variable name. Holes are names ONLY —
    /// `${1 + 2}` is a hard error, not a template feature, so interpolation
    /// can never execute code (injection-safe by construction). `__` names
    /// are reserved, same as `!` / `@`.
    fn hole_name(body: &str) -> Result<String, ForthicError> {
        let trimmed = body.trim();
        let name = trimmed.strip_prefix('.').unwrap_or(trimmed);
        let valid = !name.is_empty()
            && name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !valid {
            return Err(ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!(
                    "Invalid interpolation hole '${{{body}}}': holes are variable names \
                     (${{name}} or ${{.name}}), not expressions. \
                     Escape a literal with \\${{"
                ),
                location: None,
                cause: None,
            });
        }
        if name.starts_with("__") {
            return Err(ForthicError::InvalidVariableName {
                forthic: "".to_string(),
                varname: name.to_string(),
                location: None,
                cause: None,
            });
        }
        Ok(name.to_string())
    }

    /// Shared value rendering for INTERPOLATE/PRINT: NULL -> null_text;
    /// json option -> compact JSON; arrays join with separator (elements
    /// render recursively, so NULL elements also use null_text);
    /// records -> JSON
    fn value_to_string(value: &ForthicValue, opts: &InterpOptions) -> String {
        match value {
            ForthicValue::Null => opts.null_text.clone(),
            _ if opts.json => {
                crate::modules::standard::json::JSONModule::forthic_to_json(value).to_string()
            }
            ForthicValue::Array(items) => items
                .iter()
                .map(|v| Self::value_to_string(v, opts))
                .collect::<Vec<_>>()
                .join(&opts.separator),
            other => crate::modules::standard::string::StringModule::stringify(other),
        }
    }

    // ===== Control Flow & Execution =====

    fn register_flow_words(module: &mut Module) {
        register_words!(module, {
            "IF" => Self::word_if,
                "( bool:boolean then:any|block else:any|block -- ? )",
                "Select then if bool is truthy, else else; blocks execute lazily (e.g. ok ( \"yes\" ) ( \"no\" ) IF).";
            "WHEN" => Self::word_when,
                "( bool:boolean block:block -- ? )",
                "If bool is truthy execute the ( ... ) block, otherwise do nothing (e.g. ok ( action ) WHEN).";
        });
    }

    /// IF: ( bool then else -- ? ) — selects `then` if truthy, else `else`.
    /// If the chosen branch is a `ForthicValue::Block`, executes it lazily;
    /// otherwise pushes the chosen value directly.
    fn word_if(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let else_branch = context.stack_pop()?;
        let then_branch = context.stack_pop()?;
        let bool_val = context.stack_pop()?;
        let chosen = if bool_val.is_truthy() {
            then_branch
        } else {
            else_branch
        };
        match chosen {
            ForthicValue::Block(block) => context.execute_block(&block),
            other => {
                context.stack_push(other);
                Ok(())
            }
        }
    }

    /// WHEN: ( bool block -- ? ) — one-sided conditional execution of a `( ... )` block
    fn word_when(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let block_val = context.stack_pop()?;
        let bool_val = context.stack_pop()?;
        match block_val {
            ForthicValue::Block(block) => {
                if bool_val.is_truthy() {
                    context.execute_block(&block)?;
                }
                Ok(())
            }
            ForthicValue::Null => Ok(()),
            other => Err(ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!(
                    "WHEN requires a ( ... ) code block, got {other:?} (e.g. cond ( ... ) WHEN)"
                ),
                location: None,
                cause: None,
            }),
        }
    }

    // ===== Predicates =====

    fn register_predicate_words(module: &mut Module) {
        register_words!(module, {
            "TYPE-OF" => Self::word_type_of,
                "( value:any -- type:string )",
                "Return canonical lowercase type name: null, bool, number, string, array, record, date, datetime, duration, or block";
            "EMPTY?" => Self::word_empty_q,
                "( value:any -- boolean:boolean )",
                "Returns true if value is null, an empty string, or a container (array/record) with no entries";
        });
    }

    fn word_type_of(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let value = context.stack_pop()?;
        let ty = match value {
            ForthicValue::Null => "null",
            ForthicValue::Bool(_) => "bool",
            ForthicValue::Int(_) | ForthicValue::Float(_) => "number",
            ForthicValue::String(_) | ForthicValue::DotSymbol(_) => "string",
            ForthicValue::Array(_) => "array",
            ForthicValue::Record(_) => "record",
            ForthicValue::Date(_) => "date",
            ForthicValue::Time(_) => "time",
            ForthicValue::DateTime(_) => "datetime",
            ForthicValue::Duration(_) => "duration",
            ForthicValue::Block(_) => "block",
            ForthicValue::WordOptions(_) => "options",
            ForthicValue::StartArrayMarker | ForthicValue::StartRecordMarker => "marker",
        };
        context.stack_push(ForthicValue::String(ty.to_string()));
        Ok(())
    }

    #[allow(dead_code)]
    fn word_null_q(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let value = context.stack_pop()?;
        context.stack_push(ForthicValue::Bool(value.is_null()));
        Ok(())
    }

    /// EMPTY?: null, "", or a container with no entries
    fn word_empty_q(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let value = context.stack_pop()?;
        let empty = match &value {
            ForthicValue::Null => true,
            ForthicValue::String(s) => s.is_empty(),
            ForthicValue::Array(a) => a.is_empty(),
            ForthicValue::Record(r) => r.is_empty(),
            _ => false,
        };
        context.stack_push(ForthicValue::Bool(empty));
        Ok(())
    }

    #[allow(dead_code)]
    fn word_string_q(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let value = context.stack_pop()?;
        context.stack_push(ForthicValue::Bool(matches!(value, ForthicValue::String(_))));
        Ok(())
    }

    /// NUMBER?: Infinity is a number; NaN is not (ts #31 contract)
    #[allow(dead_code)]
    fn word_number_q(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let value = context.stack_pop()?;
        let is_number = match value {
            ForthicValue::Int(_) => true,
            ForthicValue::Float(f) => !f.is_nan(),
            _ => false,
        };
        context.stack_push(ForthicValue::Bool(is_number));
        Ok(())
    }

    #[allow(dead_code)]
    fn word_record_q(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let value = context.stack_pop()?;
        context.stack_push(ForthicValue::Bool(matches!(value, ForthicValue::Record(_))));
        Ok(())
    }

    // ===== Error Handling (Rust Result semantics; see backlog item 20) =====

    fn register_error_words(module: &mut Module) {
        register_words!(module, {
            "TRY" => Self::word_try,
                "( block:block -- outcome:record )",
                "Execute a ( ... ) block, capturing the outcome as data: {'ok': value} on success, {'error': {message, error_type}} on failure (stack restored on failure)";
            "OK?" => Self::word_ok_q,
                "( outcome:record -- boolean:boolean )",
                "True if outcome is an ok record (structural: has an 'ok' key)";
            "ERROR?" => Self::word_error_q,
                "( outcome:record -- boolean:boolean )",
                "True if outcome is an error record (structural: has an 'error' key)";
            "UNWRAP" => Self::word_unwrap,
                "( outcome:record [options:WordOptions] -- value:any )",
                "Extract the ok value from a TRY outcome; re-raises on error unless { .default val } ~> is provided (e.g. outcome { .default {} } ~> UNWRAP; null is a valid default).";
            "FAIL" => Self::word_fail,
                "( message:string -- ! )",
                "Raise an error with message (catchable by TRY; e.g. cond ( \"conflict\" FAIL ) WHEN).";
        });
    }

    fn word_fail(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let msg_val = context.stack_pop()?;
        let message = match msg_val {
            ForthicValue::String(s) => s,
            other => crate::modules::standard::string::StringModule::stringify(&other),
        };
        Err(ForthicError::InvalidOperation {
            forthic: String::new(),
            message,
            location: None,
            cause: None,
        })
    }

    /// TRY: ( block -- outcome )
    fn word_try(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let block = match context.stack_pop()? {
            ForthicValue::Block(b) => b,
            other => {
                return Err(ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: format!(
                        "TRY requires a ( ... ) code block, got {other:?} (e.g. ( ... ) TRY)"
                    ),
                    location: None,
                    cause: None,
                })
            }
        };

        let snapshot = context.stack_snapshot();
        let module_depth = context.module_stack_depth();

        match context.execute_block(&block) {
            Ok(()) => {
                // Payload = top of stack IF the run changed the stack at all
                // (covers transforms like '2 *' that consume and push,
                // leaving the length unchanged). Note: rs compares
                // structurally (PartialEq) where ts compares identity —
                // code that replaces a value with an equal one reads as
                // "unchanged" here; behaviorally indistinguishable.
                let after = context.stack_snapshot();
                let unchanged = after == snapshot;
                let payload = if !unchanged && !after.is_empty() {
                    context.stack_pop()?
                } else {
                    ForthicValue::Null
                };
                context.stack_push(ok_outcome(payload));
            }
            Err(e) => {
                context.stack_restore(snapshot);
                while context.module_stack_depth() > module_depth {
                    let _ = context.module_stack_pop();
                }
                context.stack_push(error_outcome(&e));
            }
        }
        Ok(())
    }

    fn is_outcome_with(value: &ForthicValue, key: &str) -> bool {
        matches!(value, ForthicValue::Record(rec) if rec.contains_key(key))
    }

    fn word_ok_q(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let outcome = context.stack_pop()?;
        context.stack_push(ForthicValue::Bool(Self::is_outcome_with(&outcome, "ok")));
        Ok(())
    }

    fn word_error_q(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let outcome = context.stack_pop()?;
        context.stack_push(ForthicValue::Bool(Self::is_outcome_with(&outcome, "error")));
        Ok(())
    }

    /// UNWRAP: ( outcome -- value ) — ok: push the value; error: re-raise
    /// preserving message and error_type (like Rust, the concrete variant
    /// becomes a generic wrapper — Err(e).unwrap() panics with Debug of e)
    fn word_unwrap(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let opts = if matches!(context.stack_peek(), Some(ForthicValue::WordOptions(_))) {
            match context.stack_pop()? {
                ForthicValue::WordOptions(o) => Some(o),
                _ => None,
            }
        } else {
            None
        };
        let outcome = context.stack_pop()?;
        if let ForthicValue::Record(rec) = &outcome {
            if let Some(value) = rec.get("ok") {
                context.stack_push(value.clone());
                return Ok(());
            }
            if let Some(info) = rec.get("error") {
                if let Some(default_val) = opts.as_ref().and_then(|o| o.get("default")) {
                    context.stack_push(default_val.clone());
                    return Ok(());
                }
                let (message, error_type) = match info {
                    ForthicValue::Record(info) => (
                        info.get("message")
                            .and_then(|m| m.as_string())
                            .unwrap_or("UNWRAP of error outcome")
                            .to_string(),
                        info.get("error_type")
                            .and_then(|t| t.as_string())
                            .map(str::to_string),
                    ),
                    _ => ("UNWRAP of error outcome".to_string(), None),
                };
                let suffix = error_type.map(|t| format!(" ({t})")).unwrap_or_default();
                return Err(ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: format!("{message}{suffix}"),
                    location: None,
                    cause: None,
                });
            }
        }
        Err(ForthicError::InvalidOperation {
            forthic: String::new(),
            message: "UNWRAP requires a TRY outcome record with an 'ok' or 'error' key".to_string(),
            location: None,
            cause: None,
        })
    }

    #[allow(dead_code)]
    fn word_unwrap_or(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let default_value = context.stack_pop()?;
        let outcome = context.stack_pop()?;
        if let ForthicValue::Record(rec) = &outcome {
            if let Some(value) = rec.get("ok") {
                context.stack_push(value.clone());
                return Ok(());
            }
            if rec.contains_key("error") {
                context.stack_push(default_value);
                return Ok(());
            }
        }
        Err(ForthicError::InvalidOperation {
            forthic: String::new(),
            message: "UNWRAP-OR requires a TRY outcome record with an 'ok' or 'error' key"
                .to_string(),
            location: None,
            cause: None,
        })
    }

    /// Get the underlying module
    pub fn module(&self) -> &Module {
        &self.module
    }

    /// Get a mutable reference to the underlying module
    pub fn module_mut(&mut self) -> &mut Module {
        &mut self.module
    }

    // ===== Stack Operations =====

    fn register_stack_words(module: &mut Module) {
        // DROP pops the top of stack — ts-canonical name; the classic POP is dropped
        register_words!(module, {
            "DROP" => Self::word_drop,
                "( a:any -- )",
                "Removes top item from stack";
            "DUP" => Self::word_dup,
                "( a:any -- a:any a:any )",
                "Duplicates top stack item";
            "SWAP" => Self::word_swap,
                "( a:any b:any -- b:any a:any )",
                "Swaps top two stack items";
        });
    }

    fn word_drop(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        context.stack_pop()?;
        Ok(())
    }

    fn word_dup(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;
        context.stack_push(val.clone());
        context.stack_push(val);
        Ok(())
    }

    fn word_swap(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let b = context.stack_pop()?;
        let a = context.stack_pop()?;
        context.stack_push(b);
        context.stack_push(a);
        Ok(())
    }

    // ===== Lexical Variable Operations (STORE / LOAD) =====

    fn register_variable_words(module: &mut Module) {
        register_words!(module, {
            "STORE" => Self::word_store,
                "( value:any .name -- )",
                "Bind value to a lexical variable (e.g. 'active' .status STORE)";
            "LOAD" => Self::word_load,
                "( .name -- value:any )",
                "Read a lexical variable onto the stack (read-only; errors if unset)";
        });
    }

    fn is_valid_var_name(name: &str) -> bool {
        !name.is_empty()
            && name.chars().count() <= 64
            && !name.starts_with("__")
            && !name.chars().any(char::is_whitespace)
    }

    /// STORE: ( value .name -- ) — binds `.name` in the active lexical frame.
    /// Validates variable names (forthic-ts #67) and gives a one-line reversed-arg
    /// fix hint when value and name are swapped (e.g. `.status "active" STORE`).
    fn word_store(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let raw_name = context.stack_pop_raw()?;
        let raw_value = context.stack_pop_raw()?;

        let varname = match &raw_name {
            ForthicValue::DotSymbol(s) | ForthicValue::String(s) if Self::is_valid_var_name(s) => {
                // Catch `.name "value" STORE` when the lower item is a DotSymbol and top is a plain String
                if matches!(raw_name, ForthicValue::String(_))
                    && matches!(raw_value, ForthicValue::DotSymbol(_))
                {
                    let intended_name = raw_value.as_string().unwrap_or("name");
                    return Err(ForthicError::InvalidOperation {
                        forthic: String::new(),
                        message: format!(
                            "STORE takes value first, then .name; got .{intended_name} below string (hint: \"{s}\" .{intended_name} STORE)"
                        ),
                        location: None,
                        cause: None,
                    });
                }
                s.clone()
            }
            ForthicValue::DotSymbol(s) | ForthicValue::String(s) if s.starts_with("__") => {
                return Err(ForthicError::InvalidVariableName {
                    forthic: String::new(),
                    varname: s.clone(),
                    location: None,
                    cause: None,
                });
            }
            other => {
                let desc = match other {
                    ForthicValue::String(s) | ForthicValue::DotSymbol(s) => {
                        if s.is_empty() {
                            "an empty string".to_string()
                        } else if s.chars().any(char::is_whitespace) {
                            format!("a string with whitespace ({} chars)", s.chars().count())
                        } else {
                            format!("a string over 64 chars ({} chars)", s.chars().count())
                        }
                    }
                    _ => format!("{other:?}"),
                };
                let hint = match &raw_value {
                    ForthicValue::DotSymbol(n) | ForthicValue::String(n)
                        if Self::is_valid_var_name(n) =>
                    {
                        format!(" STORE takes value first, then .name: <value> .{n} STORE")
                    }
                    _ => " STORE takes value first, then .name: <value> .name STORE".to_string(),
                };
                return Err(ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: format!("STORE needs a variable name on top; got {desc}.{hint}"),
                    location: None,
                    cause: None,
                });
            }
        };

        context.store_var(varname, raw_value.unwrap_dot_symbol());
        Ok(())
    }

    /// LOAD: ( .name -- value ) — read-only lookup across lexical frames.
    fn word_load(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let varname_val = context.stack_pop()?;
        match varname_val {
            ForthicValue::String(varname) => {
                if varname.starts_with("__") {
                    return Err(ForthicError::InvalidVariableName {
                        forthic: String::new(),
                        varname,
                        location: None,
                        cause: None,
                    });
                }
                match context.find_variable_value(&varname) {
                    Some(value) => {
                        context.stack_push(value);
                        Ok(())
                    }
                    None => Err(ForthicError::UnknownVariable {
                        forthic: String::new(),
                        varname,
                        location: None,
                        cause: None,
                    }),
                }
            }
            other => Err(ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!("LOAD requires a variable name (.name), got {other:?}"),
                location: None,
                cause: None,
            }),
        }
    }

    // ===== Control Flow Operations =====

    fn register_control_words(module: &mut Module) {
        register_words!(module, {
            "NULL" => Self::word_null,
                "( -- null:null )",
                "Pushes null onto stack";
            "DEFAULT" => Self::word_default,
                "( value:any default_value:any -- result:any )",
                "Returns value, or default if value is null or empty string";
        });
    }

    fn word_null(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        context.stack_push(ForthicValue::Null);
        Ok(())
    }

    #[allow(dead_code)]
    fn word_is_array(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;
        let is_array = matches!(val, ForthicValue::Array(_));
        context.stack_push(ForthicValue::Bool(is_array));
        Ok(())
    }

    fn word_default(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let default_value = context.stack_pop()?;
        let value = context.stack_pop()?;

        match value {
            ForthicValue::Null => context.stack_push(default_value),
            ForthicValue::String(s) if s.is_empty() => context.stack_push(default_value),
            _ => context.stack_push(value),
        }

        Ok(())
    }

    // ===== Options Operations =====

    fn register_options_words(module: &mut Module) {
        register_words!(module, {
            "~>" => Self::word_to_options,
                "( opts:record|array -- options:WordOptions )",
                "Convert a { .k v } record or [.k v] array to WordOptions";
        });
    }

    fn word_to_options(context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let val = context.stack_pop()?;

        match val {
            ForthicValue::Record(map) => {
                context.stack_push(ForthicValue::WordOptions(WordOptions::from_record(&map)));
            }
            ForthicValue::Array(arr) => match WordOptions::from_flat_array(&arr) {
                Ok(options) => context.stack_push(ForthicValue::WordOptions(options)),
                Err(_) => context.stack_push(ForthicValue::Null),
            },
            _ => context.stack_push(ForthicValue::Null),
        }

        Ok(())
    }
}

impl Default for CoreModule {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    //! The ${name} hole grammar and rendering options are pinned here at
    //! the helper level (INTERPOLATE itself is also covered by the Batch 4
    //! integration tests); PRINT shares these internals.

    use super::*;
    use crate::interpreter::Interpreter;

    fn opts() -> InterpOptions {
        InterpOptions {
            separator: ", ".to_string(),
            null_text: String::new(),
            json: false,
        }
    }

    fn interpolate(setup: &str, template: &str) -> String {
        let mut interp = Interpreter::standard("UTC");
        if !setup.is_empty() {
            interp.run(setup).unwrap();
        }
        CoreModule::interpolate_string(&mut interp, template, &opts()).unwrap()
    }

    #[test]
    fn test_holes_are_explicit() {
        assert_eq!(interpolate("7 .x STORE", "x is ${x}"), "x is 7");
        // The dot-symbol spelling works too; body whitespace trims
        assert_eq!(interpolate("7 .x STORE", "${.x} leads"), "7 leads");
        assert_eq!(interpolate("7 .x STORE", "${ x } spaced"), "7 spaced");
        // No hole without the full ${...} shape — bare dots and braces
        // are literal text
        assert_eq!(
            interpolate("7 .x STORE", "file.x {x} $x"),
            "file.x {x} $x"
        );
    }

    #[test]
    fn test_escaped_holes_stay_literal() {
        assert_eq!(
            interpolate("7 .x STORE", r"literal \${x} here"),
            "literal ${x} here"
        );
        // The escape survives adjacent real holes
        assert_eq!(interpolate("7 .x STORE", r"\${x} ${x}"), "${x} 7");
    }

    #[test]
    fn test_lookup_is_read_only() {
        let mut interp = Interpreter::standard("UTC");
        let rendered = CoreModule::interpolate_string(&mut interp, "v: ${nope}", &opts()).unwrap();
        assert_eq!(rendered, "v: ", "miss renders as null_text (default '')");
        // ...and the miss created NOTHING (only ! / !@ get-or-create)
        assert!(interp.find_variable_value("nope").is_none());
    }

    #[test]
    fn test_non_name_holes_are_errors_not_expressions() {
        let mut interp = Interpreter::standard("UTC");
        for template in ["${1 + 2}", "${}", "${x y}", "${x:-default}", "${9lives}"] {
            let err = CoreModule::interpolate_string(&mut interp, template, &opts()).unwrap_err();
            assert!(
                err.to_string().contains("not expressions"),
                "{template} -> {err}"
            );
        }
    }

    #[test]
    fn test_dunder_hole_names_error() {
        let mut interp = Interpreter::standard("UTC");
        let err = CoreModule::interpolate_string(&mut interp, "${__x}", &opts()).unwrap_err();
        assert!(matches!(err, ForthicError::InvalidVariableName { .. }));
    }

    #[test]
    fn test_value_rendering_options() {
        let mut interp = Interpreter::standard("UTC");
        interp.run("[ 1 NULL 3 ] .items STORE").unwrap();

        let rendered =
            CoreModule::interpolate_string(&mut interp, "items: ${items}", &opts()).unwrap();
        assert_eq!(
            rendered, "items: 1, , 3",
            "arrays join with separator; NULL elements use null_text"
        );

        let json_opts = InterpOptions {
            json: true,
            ..opts()
        };
        let rendered =
            CoreModule::interpolate_string(&mut interp, "items: ${items}", &json_opts).unwrap();
        assert_eq!(rendered, "items: [1,null,3]");

        let na_opts = InterpOptions {
            separator: " | ".to_string(),
            null_text: "N/A".to_string(),
            json: false,
        };
        let rendered = CoreModule::interpolate_string(&mut interp, "${items}", &na_opts).unwrap();
        assert_eq!(rendered, "1 | N/A | 3");
        let rendered = CoreModule::interpolate_string(&mut interp, "${unset}", &na_opts).unwrap();
        assert_eq!(rendered, "N/A", "misses use null_text too");
    }

    #[test]
    fn test_records_render_as_json() {
        assert_eq!(
            interpolate("[ [ 'a' 1 ] ] FROM-ENTRIES .rec STORE", "rec: ${rec}"),
            r#"rec: {"a":1}"#
        );
    }
}
