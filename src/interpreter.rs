//! Forthic interpreter - Core execution engine
//!
//! This module provides the main interpreter that executes Forthic code.
//!
//! # Components
//!
//! - **Stack**: Data stack for values
//! - **Interpreter**: Main execution engine with tokenizer integration
//!
//! # Example
//!
//! ```no_run
//! use forthic::interpreter::Interpreter;
//! use forthic::module::Module;
//!
//! let mut interp = Interpreter::new("UTC");
//! // interp.run("42 3.14 'hello'").unwrap();
//! ```

use crate::errors::{CodeLocation, ForthicError};
use crate::literals::{to_bool, to_float, to_int, to_literal_date, to_time, to_zoned_datetime};
use crate::literals::{CompiledBlock, ForthicValue, LiteralHandler};
use crate::module::{
    DefinitionWord, InterpreterContext, Module, PushBlockWord, PushValueWord, Word,
};
use crate::policy::{
    CapabilitySet, ExecContext, PolicyDecision, PolicyHook, StackEffect, StackType, TraceEvent,
    TraceSink, WordProperties,
};
use crate::tokenizer::{Token, TokenType, Tokenizer};
use indexmap::IndexMap;
use std::collections::HashMap;
use std::sync::Arc;

// ========================================
// Static Header Parsing & CompiledProgram
// ========================================

/// Parse static `# requires: mod1, mod2, ...` headers from a Forthic script.
///
/// Deduplicates module names while preserving declaration order.
pub fn parse_requires(code: &str) -> Vec<String> {
    let mut requires = Vec::new();
    for line in code.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('#') {
            let rest = rest.trim();
            if let Some(mods) = rest.strip_prefix("requires:") {
                for item in mods.split(',') {
                    let name = item.trim();
                    if !name.is_empty() && !requires.iter().any(|r| r == name) {
                        requires.push(name.to_string());
                    }
                }
            }
        }
    }
    requires
}

/// Concise LLM-guiding hint when a cut or renamed legacy `forthic-ts` v0 word
/// is encountered during `compile()` or `run()`.
pub fn legacy_word_hint(name: &str) -> Option<&'static str> {
    match name {
        "VARIABLES" | "!" | "!@" => {
            Some("use 'value .name STORE' (lexical variables need no declaration)")
        }
        "@" => Some("use '.name LOAD'"),
        "USE-MODULES" | "MODULE" | "END-MODULE" | "APP-MODULE" => {
            Some("use static '# requires: mod1, mod2' headers with prefixed module.WORD calls")
        }
        "IF-RUN" => Some("use 'cond ( then ) ( else ) IF'"),
        "DEFAULT-RUN" => Some("use 'DEFAULT' or 'IF' with a ( ... ) block"),
        "RUN" => Some("runtime string RUN is removed in v1.0; use static ( ... ) blocks"),
        "REC@" | "JQ@" => Some("use 'GET' (container path -- value)"),
        "<REC!" | "JQ!" => Some("use 'SET' (container path value -- container)"),
        "DELETE" | "JQ-DEL" => Some("use 'DEL' (container path -- container)"),
        "LENGTH" | "STR-LENGTH" => Some("use polymorphic 'COUNT'"),
        "FOREACH" => Some("use 'EACH'"),
        "GROUP-BY-FIELD" => Some("use unified 'GROUP-BY' (accepts field name or block)"),
        "ANY" => Some("use 'ANY?'"),
        "ALL" => Some("use 'ALL?'"),
        ">JSON" => Some("use 'TO-JSON'"),
        "JSON>" => Some("use 'FROM-JSON'"),
        ">STR" => Some("use 'TO-STRING'"),
        ">INT" => Some("use 'TO-INT'"),
        ">FLOAT" => Some("use 'TO-FLOAT'"),
        ">DATE" => Some("use 'TO-DATE'"),
        ">TIME" => Some("use 'TO-TIME'"),
        "ERROR" | "THROW" | "RAISE" | "PANIC" => {
            Some("use 'FAIL' (e.g. \"invalid input\" FAIL)")
        }
        "=" => Some("use '==' for equality or 'val .name STORE' for assignment"),
        "&&" => Some("use 'AND'"),
        "||" => Some("use 'OR'"),
        "HAS-KEY?" => Some("use polymorphic 'CONTAINS?' (works on arrays, records, and strings)"),
        "NULL?" => Some("use 'NULL ==' or 'TYPE-OF \"null\" =='"),
        "ARRAY?" => Some("use 'TYPE-OF \"array\" =='"),
        "RECORD?" => Some("use 'TYPE-OF \"record\" =='"),
        "STRING?" => Some("use 'TYPE-OF \"string\" =='"),
        "NUMBER?" => Some("use 'TYPE-OF \"number\" =='"),
        "UNWRAP-OR" => Some("use 'UNWRAP' with '{ .default val } ~>'"),
        "JSON-PRETTIFY" => Some("use 'TO-JSON' with '{ .pretty true } ~>'"),
        "RE-REPLACE" => Some("use 'REPLACE' with '{ .regex true } ~>'"),
        "RE-MATCH-ALL" => Some("use 'RE-MATCH' with '{ .all true } ~>'"),
        "FORMAT-FIXED" => Some("use 'TO-STRING' with '{ .digits n } ~>'"),
        "SORT-BY" => Some("use 'SORT' with '{ .by field_or_block } ~>' (and optional '.desc true')"),
        "UNIQUE-BY" => Some("use 'UNIQUE' with '{ .by field_or_block } ~>'"),
        "MIN-BY" => Some("use 'MIN' with '{ .by field_or_block } ~>'"),
        "MAX-BY" => Some("use 'MAX' with '{ .by field_or_block } ~>'"),
        "CONCAT" => Some("use '\"\" JOIN'"),
        "URL-ENCODE" | "URL-DECODE" | "SUBSTR" => {
            Some("use 'REPLACE', 'SPLIT', or 'RE-MATCH'")
        }
        "MEAN" | "PRODUCT" | "SQRT" | "CLAMP" | "FLOOR" | "CEIL" | "MOD" => {
            Some("compose using core math ('+', '-', '*', '/', 'SUM', 'MIN', 'MAX', 'ROUND', 'ABS', 'REDUCE')")
        }
        "TO-TIME" | "AT" => Some("use 'TO-DATE' or 'TO-DATETIME'"),
        "DATE>STR" | "DATE-TO-STRING" | "TIME>STR" | "TIME-TO-STRING" => {
            Some("use polymorphic 'TO-STRING'")
        }
        "DATE>INT" => Some("use 'TO-STRING' or 'YEAR'/'MONTH'"),
        ">TIMESTAMP" => Some("use 'TO-STRING' for ISO timestamps"),
        "TIMESTAMP>DATETIME" => Some("use 'TO-DATETIME' (accepts epoch seconds or ISO strings)"),
        "AM" | "PM" => Some("use 12-hour time literals like 9:00 AM / 2:30 PM or 'TO-TIME'"),
        "REC" => Some("use '{ .key value }' record literals or 'FROM-ENTRIES'"),
        "BY-FIELD" | "INDEX" => Some("use 'INDEX-BY' (unique 1-to-1) or 'GROUP-BY' (multi-item fibers)"),
        "SORT-U" => Some("use 'SORT UNIQUE'"),
        "INVERT-KEYS" => Some("use 'TO-ENTRIES', 'MAP', and 'GROUP-BY'"),
        "TAKE-LAST" => Some("use 'REVERSE n TAKE REVERSE' or 'SLICE'"),
        "KEY-OF" => Some("use 'FIND' or 'HAS-KEY?'"),
        "GROUPS-OF" | "NUMBERED" | "ZIP-WITH" | "MAP-AT" | "TIMES-RUN" | "UNPACK" => {
            Some("compose using core shapes: 'MAP', 'FILTER', 'REDUCE', 'ZIP', 'RANGE', 'GET'/'SET'")
        }
        "LINES" => Some("use '\"\\n\" SPLIT'"),
        "UNLINES" => Some("use '\"\\n\" JOIN'"),
        "TRIM-PREFIX" | "TRIM-SUFFIX" => Some("use 'RE-REPLACE' or 'REPLACE'"),
        "SPLICE" => Some("use 'SUBSTR' and 'CONCAT'"),
        "ASCII" => Some("use 'RE-REPLACE'"),
        "XOR" | "NAND" => Some("compose using 'AND', 'OR', 'NOT'"),
        "PEEK!" | "STACK!" | "NOP" => Some("use 'PRINT' for output; debug halt words were removed in v1.0"),
        "STRIP" => Some("use 'TRIM'"),
        "GREP" | "GREP-V" | "SED" | "CUT" => {
            Some("use 'FILTER', 'RE-MATCH?', 'RE-REPLACE', or 'SPLIT'")
        }
        "/N" | "/T" => Some("use string escapes '\\n' or '\\t'"),
        _ => None,
    }
}

/// Statically compiled Forthic program produced by [`Interpreter::compile`].
///
/// Can be inspected by `fxsh verify` (capabilities, properties, tags, `# requires:`)
/// before executing a single word via [`Interpreter::execute_compiled`].
#[derive(Clone)]
pub struct CompiledProgram {
    pub requires: Vec<String>,
    pub definitions: Vec<Arc<DefinitionWord>>,
    pub words: Vec<Arc<dyn Word>>,
    pub locations: Vec<Option<CodeLocation>>,
}

impl std::fmt::Debug for CompiledProgram {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.words.iter().map(|w| w.name()).collect();
        f.debug_struct("CompiledProgram")
            .field("requires", &self.requires)
            .field("definitions", &self.definitions.len())
            .field("words", &names)
            .finish()
    }
}

impl CompiledProgram {
    /// Functorial union of capabilities across all top-level words (and any
    /// nested static `( ... )` blocks or referenced definitions).
    pub fn capabilities(&self) -> CapabilitySet {
        self.words
            .iter()
            .fold(CapabilitySet::empty(), |acc, w| acc.union(&w.capabilities()))
    }

    /// Functorial composition of algebraic properties and policy tags across
    /// all top-level words (including nested static blocks).
    pub fn properties(&self) -> WordProperties {
        self.words
            .iter()
            .fold(WordProperties::pure().with_idempotent(true), |acc, w| {
                acc.compose(&w.properties())
            })
    }
}

// ========================================
// Special Word Classes
// ========================================

/// EndArrayWord - Collects items from stack into an array
///
/// Pops items from the stack until a START_ARRAY marker is found,
/// then pushes them as a single array in the correct order.
#[derive(Debug, Clone)]
pub struct EndArrayWord;

impl Default for EndArrayWord {
    fn default() -> Self {
        Self::new()
    }
}

impl EndArrayWord {
    pub fn new() -> Self {
        Self
    }
}

impl Word for EndArrayWord {
    fn name(&self) -> &str {
        "]"
    }

    fn signature(&self) -> StackEffect {
        StackEffect::variadic(vec![StackType::List])
    }

    fn execute(&self, context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let mut items = Vec::new();

        // Pop raw items until we find START_ARRAY marker
        loop {
            let item = match context.stack_pop_raw() {
                Ok(v) => v,
                Err(ForthicError::StackUnderflow { .. }) => {
                    return Err(ForthicError::InvalidOperation {
                        forthic: String::new(),
                        message: "Unmatched ']' (no matching '[')".to_string(),
                        location: None,
                        cause: None,
                    });
                }
                Err(e) => return Err(e),
            };
            match item {
                ForthicValue::StartArrayMarker => break,
                ForthicValue::StartRecordMarker => {
                    return Err(ForthicError::InvalidOperation {
                        forthic: String::new(),
                        message: "Mismatched collection delimiter: expected '}', found ']'"
                            .to_string(),
                        location: None,
                        cause: None,
                    });
                }
                other => items.push(other.unwrap_dot_symbol()),
            }
        }

        // Reverse to get correct order
        items.reverse();

        // Push as array
        context.stack_push(ForthicValue::Array(items));
        Ok(())
    }
}

/// EndRecordWord - Collects strictly alternating `.key value` pairs into a Record
///
/// Pops raw items from the stack until a START_RECORD marker is found,
/// validates that every key is a `DotSymbol` with a paired value, and pushes
/// a `ForthicValue::Record`.
#[derive(Debug, Clone)]
pub struct EndRecordWord;

impl Default for EndRecordWord {
    fn default() -> Self {
        Self::new()
    }
}

impl EndRecordWord {
    pub fn new() -> Self {
        Self
    }
}

impl Word for EndRecordWord {
    fn name(&self) -> &str {
        "}"
    }

    fn signature(&self) -> StackEffect {
        StackEffect::variadic(vec![StackType::Record])
    }

    fn execute(&self, context: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let mut raw_items = Vec::new();

        loop {
            let item = match context.stack_pop_raw() {
                Ok(v) => v,
                Err(ForthicError::StackUnderflow { .. }) => {
                    return Err(ForthicError::InvalidOperation {
                        forthic: String::new(),
                        message: "Unmatched '}' (no matching '{')".to_string(),
                        location: None,
                        cause: None,
                    });
                }
                Err(e) => return Err(e),
            };
            match item {
                ForthicValue::StartRecordMarker => break,
                ForthicValue::StartArrayMarker => {
                    return Err(ForthicError::InvalidOperation {
                        forthic: String::new(),
                        message: "Mismatched collection delimiter: expected ']', found '}'"
                            .to_string(),
                        location: None,
                        cause: None,
                    });
                }
                other => raw_items.push(other),
            }
        }

        raw_items.reverse();

        let mut map = indexmap::IndexMap::new();
        let mut iter = raw_items.into_iter();
        while let Some(key_item) = iter.next() {
            let key = match key_item {
                ForthicValue::DotSymbol(k) => k,
                other => {
                    return Err(ForthicError::InvalidOperation {
                        forthic: String::new(),
                        message: format!(
                            "Record literal key must be a .dot-symbol, got {other:?} (if a word inside '{{ ... }}' consumed the preceding .key, compute its value before or without touching the key)"
                        ),
                        location: None,
                        cause: None,
                    });
                }
            };

            let value = match iter.next() {
                Some(v) => v.unwrap_dot_symbol(),
                None => {
                    return Err(ForthicError::InvalidOperation {
                        forthic: String::new(),
                        message: format!(
                            "Record literal key '.{key}' is missing a value (every key in '{{ ... }}' requires a value)"
                        ),
                        location: None,
                        cause: None,
                    });
                }
            };

            map.insert(key, value);
        }

        context.stack_push(ForthicValue::Record(map));
        Ok(())
    }
}

// ========================================
// Stack
// ========================================

/// Stack - Data stack for the Forthic interpreter
///
/// Wraps a Vec<ForthicValue> and provides stack operations.
///
/// # Examples
///
/// ```
/// use forthic::interpreter::Stack;
/// use forthic::literals::ForthicValue;
///
/// let mut stack = Stack::new();
/// stack.push(ForthicValue::Int(42));
/// stack.push(ForthicValue::String("hello".to_string()));
///
/// assert_eq!(stack.len(), 2);
/// assert_eq!(stack.pop().unwrap(), ForthicValue::String("hello".to_string()));
/// assert_eq!(stack.pop().unwrap(), ForthicValue::Int(42));
/// assert!(stack.is_empty());
/// ```
#[derive(Debug, Clone)]
pub struct Stack {
    items: Vec<ForthicValue>,
}

impl Stack {
    /// Create a new empty stack
    pub fn new() -> Self {
        Self { items: Vec::new() }
    }

    /// Push a value onto the stack
    pub fn push(&mut self, value: ForthicValue) {
        self.items.push(value);
    }

    /// Pop a raw value from the stack (preserving `ForthicValue::DotSymbol`).
    ///
    /// Returns an error if the stack is empty.
    pub fn pop_raw(&mut self) -> Result<ForthicValue, ForthicError> {
        self.items
            .pop()
            .ok_or_else(|| ForthicError::StackUnderflow {
                forthic: String::new(),
                location: None,
                cause: None,
            })
    }

    /// Pop a value from the stack, unwrapping `DotSymbol` to `String`.
    ///
    /// Returns an error if the stack is empty.
    pub fn pop(&mut self) -> Result<ForthicValue, ForthicError> {
        self.pop_raw().map(ForthicValue::unwrap_dot_symbol)
    }

    /// Peek at the top value without removing it
    pub fn peek(&self) -> Option<&ForthicValue> {
        self.items.last()
    }

    /// Get the number of items on the stack
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Check if the stack is empty
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Clear all items from the stack
    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Get an item at a specific index (0 is bottom of stack)
    pub fn get(&self, index: usize) -> Option<&ForthicValue> {
        self.items.get(index)
    }

    /// Get a mutable reference to an item at a specific index
    pub fn get_mut(&mut self, index: usize) -> Option<&mut ForthicValue> {
        self.items.get_mut(index)
    }

    /// Get a reference to all items
    /// Replace the stack's contents wholesale (used by TRY's transactional
    /// restore)
    pub fn set_items(&mut self, items: Vec<ForthicValue>) {
        self.items = items;
    }

    pub fn items(&self) -> &[ForthicValue] {
        &self.items
    }

    /// Duplicate the stack (shallow copy)
    pub fn dup(&self) -> Self {
        Self {
            items: self.items.clone(),
        }
    }
}

impl Default for Stack {
    fn default() -> Self {
        Self::new()
    }
}

/// Interpreter - Main Forthic execution engine
///
/// Manages the data stack, module stack, and execution state.
///
/// # Examples
///
/// ```no_run
/// use forthic::interpreter::Interpreter;
///
/// let mut interp = Interpreter::new("UTC");
/// // Future: interp.run("42 3 +").unwrap();
/// ```
pub struct Interpreter {
    /// Data stack for values
    stack: Stack,

    /// Application module (root module with empty name)
    app_module: Module,

    /// Module stack for nested module contexts
    module_stack: Vec<Module>,

    /// Tokenizer stack for nested code execution
    tokenizer_stack: Vec<Tokenizer>,

    /// Timezone for date/time operations
    timezone: String,

    /// Whether we're currently compiling a definition
    is_compiling: bool,

    /// Whether the current definition is a memo
    is_memo_definition: bool,

    /// Current definition being compiled
    cur_definition: Option<DefinitionWord>,

    /// Literal handlers for parsing values (checked in registration order)
    literal_handlers: Vec<LiteralHandler>,

    /// Execution context (resource limits, step/LLM counters, dry_run mode)
    exec_context: ExecContext,

    /// Optional runtime pre-word policy hook (None = zero-overhead allow-all)
    policy_hook: Option<Arc<dyn PolicyHook>>,

    /// Optional trace sink for Per-Run Receipts (None = zero-overhead no-op)
    trace_sink: Option<Arc<dyn TraceSink>>,

    /// Pending human-readable detail attached by the currently executing word
    pending_trace_detail: Option<String>,

    /// Lexical `.vars` frame stack (root frame at index 0; child frames pushed
    /// on `( ... )` block execution and popped on exit).
    lexical_frames: Vec<IndexMap<String, ForthicValue>>,

    /// Stack of in-progress `( ... )` blocks during `run()` tokenization.
    block_stack: Vec<(Vec<Arc<dyn Word>>, Vec<Option<CodeLocation>>, CodeLocation)>,
}

impl Interpreter {
    /// Create a new interpreter with the specified timezone
    ///
    /// # Arguments
    ///
    /// * `timezone` - Timezone string (e.g., "UTC", "America/Los_Angeles")
    ///
    /// # Examples
    ///
    /// ```
    /// use forthic::interpreter::Interpreter;
    ///
    /// let interp = Interpreter::new("UTC");
    /// ```
    pub fn new(timezone: &str) -> Self {
        let app_module = Module::new(String::new()); // Empty name for app module

        let mut interp = Self {
            stack: Stack::new(),
            app_module: app_module.clone(),
            module_stack: vec![app_module],
            tokenizer_stack: Vec::new(),
            timezone: timezone.to_string(),
            is_compiling: false,
            is_memo_definition: false,
            cur_definition: None,
            literal_handlers: Vec::new(),
            exec_context: ExecContext::new(),
            policy_hook: None,
            trace_sink: None,
            pending_trace_detail: None,
            lexical_frames: vec![IndexMap::new()],
            block_stack: Vec::new(),
        };

        // Register default literal handlers
        // Order matters: more specific handlers first
        interp.register_literal_handler(Box::new(to_bool)); // TRUE, FALSE
        interp.register_literal_handler(Box::new(to_float)); // 3.14
        interp.register_literal_handler(Box::new(to_zoned_datetime(timezone))); // 2020-06-05T10:15:00Z
        interp.register_literal_handler(Box::new(to_literal_date(timezone))); // 2020-06-05
        interp.register_literal_handler(Box::new(to_time)); // 9:00, 11:30 PM
        interp.register_literal_handler(Box::new(to_int)); // 42

        interp
    }

    /// Create an interpreter with the full standard library imported
    ///
    /// Imports all standard modules (array, boolean, core, datetime, json,
    /// math, record, string) without prefixes, so their exportable words are
    /// directly available. The counterpart of forthic-ts's
    /// `StandardInterpreter`.
    ///
    /// # Examples
    ///
    /// ```
    /// use forthic::interpreter::Interpreter;
    ///
    /// let mut interp = Interpreter::standard("UTC");
    /// interp.run("5 3 +").unwrap();
    /// ```
    pub fn standard(timezone: &str) -> Self {
        use crate::modules::standard::{
            ArrayModule, BooleanModule, CoreModule, DateTimeModule, JSONModule, MathModule,
            RecordModule, StringModule,
        };

        let mut interp = Self::new(timezone);
        interp.import_modules(vec![
            ArrayModule::new().module().clone(),
            BooleanModule::new().module().clone(),
            CoreModule::new().module().clone(),
            DateTimeModule::new().module().clone(),
            JSONModule::new().module().clone(),
            MathModule::new().module().clone(),
            RecordModule::new().module().clone(),
            StringModule::new().module().clone(),
        ]);
        interp
    }

    /// Get the timezone
    pub fn get_timezone(&self) -> &str {
        &self.timezone
    }

    /// Set the timezone
    pub fn set_timezone(&mut self, timezone: String) {
        self.timezone = timezone;
    }

    /// Get a reference to the stack
    pub fn get_stack(&self) -> &Stack {
        &self.stack
    }

    /// Get a mutable reference to the stack
    pub fn get_stack_mut(&mut self) -> &mut Stack {
        &mut self.stack
    }

    /// Set the entire stack (replacing the current stack)
    pub fn set_stack(&mut self, stack: Stack) {
        self.stack = stack;
    }

    /// Push a value onto the stack
    pub fn stack_push(&mut self, value: ForthicValue) {
        self.stack.push(value);
    }

    /// Pop a value from the stack
    pub fn stack_pop(&mut self) -> Result<ForthicValue, ForthicError> {
        self.stack.pop()
    }

    /// Peek at the top of the stack
    pub fn stack_peek(&self) -> Option<&ForthicValue> {
        self.stack.peek()
    }

    /// Get the current module (top of module stack)
    pub fn cur_module(&self) -> &Module {
        self.module_stack
            .last()
            .expect("Module stack should never be empty")
    }

    /// Get a mutable reference to the current module
    pub fn cur_module_mut(&mut self) -> &mut Module {
        self.module_stack
            .last_mut()
            .expect("Module stack should never be empty")
    }

    /// Push a module onto the module stack
    pub fn module_stack_push(&mut self, module: Module) {
        self.module_stack.push(module);
    }

    /// Pop a module from the module stack
    ///
    /// Returns an error if trying to pop the app module.
    pub fn module_stack_pop(&mut self) -> Result<Module, ForthicError> {
        if self.module_stack.len() <= 1 {
            return Err(ForthicError::StackUnderflow {
                forthic: "Cannot pop app module".to_string(),
                location: None,
                cause: None,
            });
        }
        Ok(self.module_stack.pop().unwrap())
    }

    /// Get the application module
    pub fn get_app_module(&self) -> &Module {
        &self.app_module
    }

    /// Get a mutable reference to the application module
    pub fn get_app_module_mut(&mut self) -> &mut Module {
        &mut self.app_module
    }

    /// Check if currently compiling a definition
    pub fn is_compiling(&self) -> bool {
        self.is_compiling
    }

    /// Set compilation state
    pub fn set_compiling(&mut self, compiling: bool) {
        self.is_compiling = compiling;
    }

    /// Check if current definition is a memo
    pub fn is_memo_definition(&self) -> bool {
        self.is_memo_definition
    }

    /// Set memo definition state
    pub fn set_memo_definition(&mut self, is_memo: bool) {
        self.is_memo_definition = is_memo;
    }

    /// Get the current definition being compiled
    pub fn get_cur_definition(&self) -> Option<&DefinitionWord> {
        self.cur_definition.as_ref()
    }

    /// Get a mutable reference to the current definition
    pub fn get_cur_definition_mut(&mut self) -> Option<&mut DefinitionWord> {
        self.cur_definition.as_mut()
    }

    /// Set the current definition
    pub fn set_cur_definition(&mut self, definition: Option<DefinitionWord>) {
        self.cur_definition = definition;
    }

    /// Reset the interpreter state
    pub fn reset(&mut self) {
        self.stack.clear();
        self.module_stack = vec![self.app_module.clone()];
        // Defense-in-depth: run() balances this stack on both paths, but a
        // reset must restore ALL parse state (ts #26 parity)
        self.tokenizer_stack.clear();
        self.is_compiling = false;
        self.is_memo_definition = false;
        self.cur_definition = None;
        self.exec_context.reset_counters();
        self.lexical_frames = vec![IndexMap::new()];
        self.block_stack.clear();
    }

    // ========================================
    // Lexical Scoping & Block Execution
    // ========================================

    /// Bind a variable in the innermost active lexical frame.
    pub fn store_var(&mut self, name: String, value: ForthicValue) {
        if let Some(frame) = self.lexical_frames.last_mut() {
            frame.insert(name, value);
        } else {
            let mut frame = IndexMap::new();
            frame.insert(name, value);
            self.lexical_frames.push(frame);
        }
    }

    /// Read a variable by searching lexical frames from innermost to outermost.
    pub fn load_var(&self, name: &str) -> Option<ForthicValue> {
        self.lexical_frames
            .iter()
            .rev()
            .find_map(|frame| frame.get(name).cloned())
    }

    /// Snapshot all currently visible lexical `.vars` (outer -> inner so inner
    /// bindings shadow outer ones) for automatic lexical capture by `( ... )`.
    pub fn snapshot_lexical_vars(&self) -> IndexMap<String, ForthicValue> {
        let mut merged = IndexMap::new();
        for frame in &self.lexical_frames {
            for (k, v) in frame {
                merged.insert(k.clone(), v.clone());
            }
        }
        merged
    }

    /// Execute a statically compiled [`CompiledBlock`] inside a fresh child
    /// lexical frame seeded with the block's captured variables.
    ///
    /// Always pops the child frame on return (including error paths), and
    /// routes every word through [`Self::dispatch_word`] so `ExecLimits`,
    /// `PolicyHook`, and `TraceSink` are enforced inside blocks.
    pub fn execute_block(&mut self, block: &CompiledBlock) -> Result<(), ForthicError> {
        let child_frame = block.captured_vars.clone().unwrap_or_default();
        self.lexical_frames.push(child_frame);

        let result = (|| {
            for (i, word) in block.words.iter().enumerate() {
                let loc = block.locations.get(i).cloned().flatten();
                self.dispatch_word(word.as_ref())
                    .map_err(|e| e.with_location(loc))?;
            }
            Ok(())
        })();

        self.lexical_frames.pop();
        result
    }

    /// Register an immutable host capability module with a mandatory non-empty
    /// prefix (e.g. `"git"`, `"fs"`, `"llm"` -> `git.LOG`, `fs.READ`, `llm.ASK`).
    pub fn register_host_module(
        &mut self,
        module: Module,
        prefix: &str,
    ) -> Result<(), ForthicError> {
        let trimmed = prefix.trim();
        if trimmed.is_empty() {
            return Err(ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!(
                    "Host module '{}' requires a non-empty prefix (mandatory module.WORD namespacing)",
                    module.get_name()
                ),
                location: None,
                cause: None,
            });
        }
        self.import_module(module, trimmed);
        Ok(())
    }

    // ========================================
    // Policy, Limits & Trace Hooks
    // ========================================

    /// Configure the execution context (limits and `dry_run` mode).
    pub fn set_exec_context(&mut self, ctx: ExecContext) {
        self.exec_context = ctx;
    }

    /// Read the active execution context.
    pub fn exec_context(&self) -> &ExecContext {
        &self.exec_context
    }

    /// Mutably access the active execution context.
    pub fn exec_context_mut(&mut self) -> &mut ExecContext {
        &mut self.exec_context
    }

    /// Attach or clear the pre-word [`PolicyHook`].
    pub fn set_policy_hook(&mut self, hook: Option<Arc<dyn PolicyHook>>) {
        self.policy_hook = hook;
    }

    /// Attach or clear the [`TraceSink`] for Per-Run Receipts.
    pub fn set_trace_sink(&mut self, sink: Option<Arc<dyn TraceSink>>) {
        self.trace_sink = sink;
    }

    /// Pre-word gate enforcing `ExecLimits` and `PolicyHook`.
    pub(crate) fn before_word_execute(
        &mut self,
        word: &dyn Word,
    ) -> Result<Option<usize>, ForthicError> {
        let caps = word.capabilities();
        let step = self
            .exec_context
            .check_and_record_step(word.name(), &caps)?;

        if let Some(hook) = self.policy_hook.clone() {
            match hook.before_word(word, &self.exec_context) {
                PolicyDecision::Allow => {}
                PolicyDecision::Deny(reason) => {
                    return Err(ForthicError::PolicyDenied {
                        forthic: String::new(),
                        word: word.name().to_string(),
                        reason,
                        location: None,
                        cause: None,
                    });
                }
                PolicyDecision::RequireApproval(reason) => {
                    return Err(ForthicError::ApprovalRequired {
                        forthic: String::new(),
                        word: word.name().to_string(),
                        reason,
                        location: None,
                        cause: None,
                    });
                }
            }
        }

        Ok(Some(step))
    }

    /// Post-word observer emitting a [`TraceEvent`] when a [`TraceSink`] is attached.
    pub(crate) fn after_word_execute(&mut self, word: &dyn Word, step: Option<usize>) {
        let detail = self.pending_trace_detail.take();
        if let Some(sink) = self.trace_sink.clone() {
            let props = word.properties();
            sink.record(TraceEvent {
                step: step.unwrap_or_else(|| self.exec_context.steps()),
                word: word.name().to_string(),
                capabilities: word.capabilities(),
                tags: props.tags,
                dropped_state: props.dropped_state,
                dry_run: self.exec_context.dry_run,
                detail,
            });
        }
    }

    /// Single synchronous dispatch path enforcing `ExecLimits`, `PolicyHook`,
    /// and `TraceSink` for every executed word (both top-level and inside
    /// `DefinitionWord`s).
    pub(crate) fn dispatch_word(&mut self, word: &dyn Word) -> Result<(), ForthicError> {
        let step = self.before_word_execute(word)?;
        word.execute(self)?;
        self.after_word_execute(word, step);
        Ok(())
    }

    // ========================================
    // Literal Handlers
    // ========================================

    /// Register a custom literal handler
    ///
    /// Handlers are checked in registration order when parsing words.
    /// More specific handlers should be registered first.
    ///
    /// # Examples
    ///
    /// ```
    /// use forthic::interpreter::Interpreter;
    /// use forthic::literals::ForthicValue;
    ///
    /// let mut interp = Interpreter::new("UTC");
    ///
    /// // Custom handler for hex numbers like 0xFF
    /// fn to_hex(s: &str) -> Option<ForthicValue> {
    ///     if s.starts_with("0x") || s.starts_with("0X") {
    ///         i64::from_str_radix(&s[2..], 16)
    ///             .ok()
    ///             .map(ForthicValue::Int)
    ///     } else {
    ///         None
    ///     }
    /// }
    ///
    /// interp.register_literal_handler(Box::new(to_hex));
    /// ```
    pub fn register_literal_handler(&mut self, handler: LiteralHandler) {
        self.literal_handlers.push(handler);
    }

    /// Unregister a literal handler
    ///
    /// Removes the first matching handler from the list.
    /// Note: Due to boxed closures, comparison is done by raw pointer to the trait object.
    pub fn unregister_literal_handler(&mut self, handler: LiteralHandler) {
        let handler_ptr = &*handler as *const dyn Fn(&str) -> Option<ForthicValue>;
        if let Some(index) = self.literal_handlers.iter().position(|h| {
            let h_ptr = &**h as *const dyn Fn(&str) -> Option<ForthicValue>;
            std::ptr::eq(h_ptr, handler_ptr)
        }) {
            let _ = self.literal_handlers.remove(index);
        }
    }

    /// Try to parse a string as a literal value
    ///
    /// Checks all registered literal handlers in order.
    /// Returns a PushValueWord if successful, None otherwise.
    ///
    /// # Examples
    ///
    /// ```
    /// use forthic::interpreter::Interpreter;
    ///
    /// let interp = Interpreter::new("UTC");
    ///
    /// // Should recognize integer
    /// assert!(interp.find_literal_word("42").is_some());
    ///
    /// // Should recognize float
    /// assert!(interp.find_literal_word("3.14").is_some());
    ///
    /// // Should recognize boolean
    /// assert!(interp.find_literal_word("TRUE").is_some());
    ///
    /// // Should not recognize unknown word
    /// assert!(interp.find_literal_word("GARBAGE").is_none());
    /// ```
    pub fn find_literal_word(&self, name: &str) -> Option<Arc<dyn Word>> {
        for handler in &self.literal_handlers {
            if let Some(value) = handler(name) {
                return Some(Arc::new(PushValueWord::new(name.to_string(), value)));
            }
        }
        None
    }

    // ========================================
    // Find Word
    // ========================================

    /// Find a word by name
    ///
    /// Searches in this order:
    /// 1. Module stack (from top to bottom) - dictionary words and variables
    /// 2. Literal handlers
    ///
    /// Returns an error if word is not found.
    pub fn find_word(&self, name: &str) -> Result<Arc<dyn Word>, ForthicError> {
        // 1. Check module stack (dictionary words + variables)
        for module in self.module_stack.iter().rev() {
            if let Some(word) = module.find_word(name) {
                return Ok(word);
            }
        }

        // 2. Check literal handlers as fallback
        if let Some(word) = self.find_literal_word(name) {
            return Ok(word);
        }

        // 3. Throw error if still not found
        let word_display = match legacy_word_hint(name) {
            Some(hint) => format!("{name} (v1.0 hint: {hint})"),
            None => name.to_string(),
        };
        Err(ForthicError::UnknownWord {
            forthic: String::new(),
            word: word_display,
            location: None,
            cause: None,
        })
    }

    // ========================================
    // Token Handlers
    // ========================================

    /// Main token dispatcher
    ///
    /// Routes tokens to appropriate handlers based on token type.
    pub fn handle_token(&mut self, token: Token) -> Result<(), ForthicError> {
        match token.token_type {
            TokenType::String => self.handle_string_token(token),
            TokenType::Comment => self.handle_comment_token(token),
            TokenType::StartArray => self.handle_start_array_token(token),
            TokenType::EndArray => self.handle_end_array_token(token),
            TokenType::StartRecord => self.handle_start_record_token(token),
            TokenType::EndRecord => self.handle_end_record_token(token),
            TokenType::StartBlock => self.handle_start_block_token(token),
            TokenType::EndBlock => self.handle_end_block_token(token),
            TokenType::StartDef => self.handle_start_definition_token(token),
            TokenType::StartMemo => self.handle_start_memo_token(token),
            TokenType::EndDef => self.handle_end_definition_token(token),
            TokenType::DotSymbol => self.handle_dot_symbol_token(token),
            TokenType::Word => self.handle_word_token(token),
            TokenType::Eos => self.handle_eos_token(token),
        }
    }

    /// Handle string literal tokens
    fn handle_string_token(&mut self, token: Token) -> Result<(), ForthicError> {
        let word = PushValueWord::new(
            "<string>".to_string(),
            ForthicValue::String(token.string.clone()),
        );
        self.handle_word(Arc::new(word), Some(token.location))
    }

    /// Handle dot-symbol tokens (.foo)
    fn handle_dot_symbol_token(&mut self, token: Token) -> Result<(), ForthicError> {
        let word = PushValueWord::new(
            "<dot-symbol>".to_string(),
            ForthicValue::DotSymbol(token.string.clone()),
        );
        self.handle_word(Arc::new(word), Some(token.location))
    }

    /// Handle start array tokens [
    fn handle_start_array_token(&mut self, token: Token) -> Result<(), ForthicError> {
        let word = PushValueWord::new(
            "<start_array_token>".to_string(),
            ForthicValue::StartArrayMarker,
        );
        self.handle_word(Arc::new(word), Some(token.location))
    }

    /// Handle end array tokens ]
    fn handle_end_array_token(&mut self, token: Token) -> Result<(), ForthicError> {
        let word = Arc::new(EndArrayWord::new());
        self.handle_word(word, Some(token.location))
    }

    /// Handle start record tokens {
    fn handle_start_record_token(&mut self, token: Token) -> Result<(), ForthicError> {
        let word = PushValueWord::new(
            "<start_record_token>".to_string(),
            ForthicValue::StartRecordMarker,
        );
        self.handle_word(Arc::new(word), Some(token.location))
    }

    /// Handle end record tokens }
    fn handle_end_record_token(&mut self, token: Token) -> Result<(), ForthicError> {
        let word = Arc::new(EndRecordWord::new());
        self.handle_word(word, Some(token.location))
    }

    /// Handle start block tokens `(`
    fn handle_start_block_token(&mut self, token: Token) -> Result<(), ForthicError> {
        self.block_stack
            .push((Vec::new(), Vec::new(), token.location));
        Ok(())
    }

    /// Handle end block tokens `)`
    fn handle_end_block_token(&mut self, token: Token) -> Result<(), ForthicError> {
        let Some((words, locations, start_loc)) = self.block_stack.pop() else {
            return Err(ForthicError::InvalidOperation {
                forthic: String::new(),
                message: "Unmatched ')' (no matching '(')".to_string(),
                location: Some(token.location),
                cause: None,
            });
        };
        let block = CompiledBlock::new(words, locations);
        let word = Arc::new(PushBlockWord::new(block));
        self.handle_word(word, Some(start_loc))
    }

    /// Handle start definition tokens :
    fn handle_start_definition_token(&mut self, token: Token) -> Result<(), ForthicError> {
        if self.is_compiling {
            return Err(ForthicError::MissingSemicolon {
                forthic: String::new(),
                location: Some(token.location),
                cause: None,
            });
        }

        self.cur_definition = Some(DefinitionWord::new(token.string.clone()));
        self.is_compiling = true;
        self.is_memo_definition = false;
        Ok(())
    }

    /// Handle start memo tokens @:
    fn handle_start_memo_token(&mut self, token: Token) -> Result<(), ForthicError> {
        if self.is_compiling {
            return Err(ForthicError::MissingSemicolon {
                forthic: String::new(),
                location: Some(token.location),
                cause: None,
            });
        }

        self.cur_definition = Some(DefinitionWord::new(token.string.clone()));
        self.is_compiling = true;
        self.is_memo_definition = true;
        Ok(())
    }

    /// Handle end definition tokens ;
    fn handle_end_definition_token(&mut self, token: Token) -> Result<(), ForthicError> {
        if !self.is_compiling || self.cur_definition.is_none() {
            return Err(ForthicError::ExtraSemicolon {
                forthic: String::new(),
                location: Some(token.location),
                cause: None,
            });
        }

        let definition = self.cur_definition.take().unwrap();

        // Add to current module
        if self.is_memo_definition {
            self.cur_module_mut().add_memo_words(Arc::new(definition));
        } else {
            self.cur_module_mut().add_word(Arc::new(definition));
        }

        self.is_compiling = false;
        Ok(())
    }

    /// Handle word tokens (identifiers)
    fn handle_word_token(&mut self, token: Token) -> Result<(), ForthicError> {
        let word = self
            .find_word(&token.string)
            .map_err(|e| e.with_location(Some(token.location.clone())))?;
        self.handle_word(word, Some(token.location))
    }

    /// Handle end-of-stream tokens
    fn handle_eos_token(&mut self, token: Token) -> Result<(), ForthicError> {
        if let Some((_, _, start_loc)) = self.block_stack.pop() {
            self.block_stack.clear();
            return Err(ForthicError::InvalidOperation {
                forthic: String::new(),
                message: "Unterminated '(' block (missing ')')".to_string(),
                location: Some(start_loc),
                cause: None,
            });
        }
        if self.is_compiling {
            return Err(ForthicError::MissingSemicolon {
                forthic: String::new(),
                location: Some(token.location),
                cause: None,
            });
        }
        Ok(())
    }

    /// Handle comment tokens (no-op)
    fn handle_comment_token(&mut self, _token: Token) -> Result<(), ForthicError> {
        // Comments are ignored
        Ok(())
    }

    /// Execute or compile a word
    ///
    /// If inside a `( ... )` block, appends to the innermost block. Otherwise,
    /// if compiling a `: ... ;` definition, appends to the current definition.
    /// Otherwise executes immediately via `dispatch_word`.
    fn handle_word(
        &mut self,
        word: Arc<dyn Word>,
        location: Option<CodeLocation>,
    ) -> Result<(), ForthicError> {
        if let Some((words, locations, _)) = self.block_stack.last_mut() {
            words.push(word);
            locations.push(location);
            Ok(())
        } else if self.is_compiling {
            if let Some(def) = &mut self.cur_definition {
                def.add_word(word, location);
            }
            Ok(())
        } else {
            self.dispatch_word(word.as_ref())
                .map_err(|e| e.with_location(location))
        }
    }

    // ========================================
    // Compile-Before-Run (Static Verification Path)
    // ========================================

    /// Statically compile Forthic source into a [`CompiledProgram`] **without
    /// executing a single word** or mutating interpreter state.
    ///
    /// Compiles `# requires:` headers, `: NAME ... ;` definitions, nested
    /// `( ... )` blocks, and top-level word sequences so `fxsh verify` can
    /// inspect capabilities, tags, and signatures pre-flight.
    pub fn compile(&self, code: &str) -> Result<CompiledProgram, ForthicError> {
        let requires = parse_requires(code);
        let mut tokenizer = Tokenizer::new(code.to_string(), None, false);

        let mut definitions: Vec<Arc<DefinitionWord>> = Vec::new();
        let mut local_defs: HashMap<String, Arc<dyn Word>> = HashMap::new();
        let mut top_words: Vec<Arc<dyn Word>> = Vec::new();
        let mut top_locations: Vec<Option<CodeLocation>> = Vec::new();

        let mut cur_def: Option<DefinitionWord> = None;
        let mut block_stack: Vec<(Vec<Arc<dyn Word>>, Vec<Option<CodeLocation>>, CodeLocation)> =
            Vec::new();

        let emit = |word: Arc<dyn Word>,
                    loc: Option<CodeLocation>,
                    block_stack: &mut Vec<(
                        Vec<Arc<dyn Word>>,
                        Vec<Option<CodeLocation>>,
                        CodeLocation,
                    )>,
                    cur_def: &mut Option<DefinitionWord>,
                    top_words: &mut Vec<Arc<dyn Word>>,
                    top_locations: &mut Vec<Option<CodeLocation>>| {
            if let Some((words, locs, _)) = block_stack.last_mut() {
                words.push(word);
                locs.push(loc);
            } else if let Some(def) = cur_def.as_mut() {
                def.add_word(word, loc);
            } else {
                top_words.push(word);
                top_locations.push(loc);
            }
        };

        loop {
            let token = tokenizer.next_token().map_err(|e| e.with_forthic(code))?;
            match token.token_type {
                TokenType::Eos => {
                    if let Some((_, _, start_loc)) = block_stack.pop() {
                        return Err(ForthicError::InvalidOperation {
                            forthic: code.to_string(),
                            message: "Unterminated '(' block (missing ')')".to_string(),
                            location: Some(start_loc),
                            cause: None,
                        });
                    }
                    if cur_def.is_some() {
                        return Err(ForthicError::MissingSemicolon {
                            forthic: code.to_string(),
                            location: Some(token.location),
                            cause: None,
                        });
                    }
                    break;
                }
                TokenType::Comment => {}
                TokenType::String => {
                    let word: Arc<dyn Word> = Arc::new(PushValueWord::new(
                        "<string>".to_string(),
                        ForthicValue::String(token.string),
                    ));
                    emit(
                        word,
                        Some(token.location),
                        &mut block_stack,
                        &mut cur_def,
                        &mut top_words,
                        &mut top_locations,
                    );
                }
                TokenType::DotSymbol => {
                    let word: Arc<dyn Word> = Arc::new(PushValueWord::new(
                        "<dot-symbol>".to_string(),
                        ForthicValue::DotSymbol(token.string),
                    ));
                    emit(
                        word,
                        Some(token.location),
                        &mut block_stack,
                        &mut cur_def,
                        &mut top_words,
                        &mut top_locations,
                    );
                }
                TokenType::StartArray => {
                    let word: Arc<dyn Word> = Arc::new(PushValueWord::new(
                        "<start_array_token>".to_string(),
                        ForthicValue::StartArrayMarker,
                    ));
                    emit(
                        word,
                        Some(token.location),
                        &mut block_stack,
                        &mut cur_def,
                        &mut top_words,
                        &mut top_locations,
                    );
                }
                TokenType::EndArray => {
                    let word: Arc<dyn Word> = Arc::new(EndArrayWord::new());
                    emit(
                        word,
                        Some(token.location),
                        &mut block_stack,
                        &mut cur_def,
                        &mut top_words,
                        &mut top_locations,
                    );
                }
                TokenType::StartRecord => {
                    let word: Arc<dyn Word> = Arc::new(PushValueWord::new(
                        "<start_record_token>".to_string(),
                        ForthicValue::StartRecordMarker,
                    ));
                    emit(
                        word,
                        Some(token.location),
                        &mut block_stack,
                        &mut cur_def,
                        &mut top_words,
                        &mut top_locations,
                    );
                }
                TokenType::EndRecord => {
                    let word: Arc<dyn Word> = Arc::new(EndRecordWord::new());
                    emit(
                        word,
                        Some(token.location),
                        &mut block_stack,
                        &mut cur_def,
                        &mut top_words,
                        &mut top_locations,
                    );
                }
                TokenType::StartBlock => {
                    block_stack.push((Vec::new(), Vec::new(), token.location));
                }
                TokenType::EndBlock => {
                    let Some((words, locs, start_loc)) = block_stack.pop() else {
                        return Err(ForthicError::InvalidOperation {
                            forthic: code.to_string(),
                            message: "Unmatched ')' (no matching '(')".to_string(),
                            location: Some(token.location),
                            cause: None,
                        });
                    };
                    let word: Arc<dyn Word> =
                        Arc::new(PushBlockWord::new(CompiledBlock::new(words, locs)));
                    emit(
                        word,
                        Some(start_loc),
                        &mut block_stack,
                        &mut cur_def,
                        &mut top_words,
                        &mut top_locations,
                    );
                }
                TokenType::StartDef | TokenType::StartMemo => {
                    if cur_def.is_some() || !block_stack.is_empty() {
                        return Err(ForthicError::MissingSemicolon {
                            forthic: code.to_string(),
                            location: Some(token.location),
                            cause: None,
                        });
                    }
                    let mut def = DefinitionWord::new(token.string);
                    def.set_location(token.location);
                    cur_def = Some(def);
                }
                TokenType::EndDef => {
                    if !block_stack.is_empty() {
                        return Err(ForthicError::InvalidOperation {
                            forthic: code.to_string(),
                            message: "Unterminated '(' block before ';'".to_string(),
                            location: Some(token.location),
                            cause: None,
                        });
                    }
                    let Some(def) = cur_def.take() else {
                        return Err(ForthicError::ExtraSemicolon {
                            forthic: code.to_string(),
                            location: Some(token.location),
                            cause: None,
                        });
                    };
                    let arc_def = Arc::new(def);
                    local_defs.insert(arc_def.name().to_string(), arc_def.clone());
                    definitions.push(arc_def);
                }
                TokenType::Word => {
                    let word = if let Some(local) = local_defs.get(&token.string) {
                        local.clone()
                    } else {
                        self.find_word(&token.string)
                            .map_err(|e| e.with_location(Some(token.location.clone())).with_forthic(code))?
                    };
                    emit(
                        word,
                        Some(token.location),
                        &mut block_stack,
                        &mut cur_def,
                        &mut top_words,
                        &mut top_locations,
                    );
                }
            }
        }

        Ok(CompiledProgram {
            requires,
            definitions,
            words: top_words,
            locations: top_locations,
        })
    }

    /// Execute a previously compiled [`CompiledProgram`], registering its
    /// definitions and routing every word through [`Self::dispatch_word`].
    pub fn execute_compiled(&mut self, program: &CompiledProgram) -> Result<(), ForthicError> {
        for def in &program.definitions {
            self.cur_module_mut().add_word(def.clone());
        }
        for (i, word) in program.words.iter().enumerate() {
            let loc = program.locations.get(i).cloned().flatten();
            self.dispatch_word(word.as_ref())
                .map_err(|e| e.with_location(loc))?;
        }
        Ok(())
    }

    // ========================================
    // Execution
    // ========================================

    /// Run Forthic code
    ///
    /// Tokenizes the input string and executes all tokens.
    ///
    /// # Arguments
    ///
    /// * `code` - Forthic code to execute
    ///
    /// # Examples
    ///
    /// ```
    /// use forthic::interpreter::Interpreter;
    ///
    /// let mut interp = Interpreter::new("UTC");
    /// // interp.run("42 3 +").unwrap();
    /// ```
    pub fn run(&mut self, code: &str) -> Result<(), ForthicError> {
        let tokenizer = Tokenizer::new(code.to_string(), None, false);
        self.tokenizer_stack.push(tokenizer);

        let result = self.run_with_tokenizer();

        self.tokenizer_stack.pop();
        // Attach this run's source to errors that lack a snippet, so
        // format_with_context can render the code with a caret (nested runs
        // keep their own source — with_forthic only fills empty fields)
        result.map_err(|e| e.with_forthic(code))
    }

    /// Execute tokens from the current tokenizer
    ///
    /// Loops through tokens, handling each one until EOS is reached.
    fn run_with_tokenizer(&mut self) -> Result<(), ForthicError> {
        loop {
            // Get the current tokenizer (must exist since run() pushes one)
            let tokenizer = self
                .tokenizer_stack
                .last_mut()
                .expect("Tokenizer stack should not be empty");

            let token = tokenizer.next_token()?;

            // Check for EOS before handling
            if token.token_type == TokenType::Eos {
                self.handle_token(token)?;
                break;
            }

            // Handle the token
            self.handle_token(token)?;
        }

        Ok(())
    }

    // ========================================
    // Tokenizer Access
    // ========================================

    /// Get the current tokenizer (top of tokenizer stack)
    ///
    /// Returns None if the tokenizer stack is empty.
    pub fn get_tokenizer(&self) -> Option<&Tokenizer> {
        self.tokenizer_stack.last()
    }

    /// Get a mutable reference to the current tokenizer
    ///
    /// Returns None if the tokenizer stack is empty.
    pub fn get_tokenizer_mut(&mut self) -> Option<&mut Tokenizer> {
        self.tokenizer_stack.last_mut()
    }

    /// Get the input string from the first (bottom) tokenizer
    ///
    /// This is useful for error messages to show the original code being executed.
    /// Returns an empty string if the tokenizer stack is empty.
    pub fn get_top_input_string(&self) -> String {
        if self.tokenizer_stack.is_empty() {
            return String::new();
        }
        self.tokenizer_stack[0].get_input_string().to_string()
    }

    // ========================================
    // Module Management
    // ========================================

    /// Register a module with the interpreter
    ///
    /// Makes the module available for use by name.
    /// Modules registered this way can be imported into other modules.
    pub fn register_module(&mut self, module: Module) {
        let name = module.get_name().to_string();
        // Word lookup during execution searches module_stack, whose bottom
        // entry is a clone of the app module taken at construction (or last
        // reset). Register into both so the module is visible to running
        // code now and survives reset().
        self.app_module
            .register_module(name.clone(), name.clone(), module.clone());
        self.module_stack[0].register_module(name.clone(), name, module);
    }

    /// Find a registered module by name
    ///
    /// Returns an error if the module is not found.
    pub fn find_module(&self, name: &str) -> Result<&Module, ForthicError> {
        self.get_app_module()
            .find_module(name)
            .ok_or_else(|| ForthicError::UnknownModule {
                forthic: String::new(),
                module_name: name.to_string(),
                location: None,
                cause: None,
            })
    }

    /// Import a module into the app module with optional prefix
    ///
    /// Convenience method that registers and imports a module in one step.
    ///
    /// # Arguments
    ///
    /// * `module` - The module to import
    /// * `prefix` - Optional prefix for the imported words (empty string for no prefix)
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use forthic::interpreter::Interpreter;
    /// use forthic::module::Module;
    ///
    /// let mut interp = Interpreter::new("UTC");
    /// let module = Module::new("math".to_string());
    ///
    /// // Import without prefix
    /// interp.import_module(module.clone(), "");
    ///
    /// // Import with prefix
    /// interp.import_module(module, "m");
    /// ```
    pub fn import_module(&mut self, module: Module, prefix: &str) {
        // Register the module first
        self.register_module(module.clone());

        // Import into both the app module and its live module_stack clone
        // (see register_module)
        self.app_module.import_module(prefix, &module);
        self.module_stack[0].import_module(prefix, &module);
    }

    /// Import multiple modules without prefixes
    ///
    /// Convenience method for importing several modules at once.
    pub fn import_modules(&mut self, modules: Vec<Module>) {
        for module in modules {
            self.import_module(module, "");
        }
    }

    // ========================================
    // Module Execution
    // ========================================

    /// Execute a module's Forthic code
    ///
    /// Pushes the module onto the module stack, runs its code, then pops it.
    /// Wraps any errors in a ModuleError for better diagnostics.
    ///
    /// # Arguments
    ///
    /// * `module` - The module to execute
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use forthic::interpreter::Interpreter;
    /// use forthic::module::Module;
    ///
    /// let mut interp = Interpreter::new("UTC");
    /// let module = Module::new_with_code("test".to_string(), ": HELLO 'world' ;".to_string());
    /// interp.run_module_code(&module).unwrap();
    /// ```
    pub fn run_module_code(&mut self, module: &Module) -> Result<(), ForthicError> {
        self.module_stack_push(module.clone());

        // Try to run the module's code
        let result = self.run(module.get_forthic_code());

        // Always pop the module, even if there was an error
        self.module_stack_pop()?;

        // If there was an error, wrap it in a Module error
        if let Err(e) = result {
            let inner_message = e.to_string();
            return Err(ForthicError::Module {
                forthic: String::new(),
                module_name: module.get_name().to_string(),
                inner_message,
                inner_error: Box::new(e),
                location: None,
                cause: None,
            });
        }

        Ok(())
    }
}

// ========================================
// InterpreterContext Implementation
// ========================================

impl InterpreterContext for Interpreter {
    fn stack_push(&mut self, value: ForthicValue) {
        self.stack.push(value);
    }

    fn get_timezone(&self) -> &str {
        &self.timezone
    }

    fn run(&mut self, code: &str) -> Result<(), ForthicError> {
        // Explicit path: `self.run(code)` here would resolve to this trait
        // method and recurse forever
        Interpreter::run(self, code)
    }

    fn stack_snapshot(&self) -> Vec<ForthicValue> {
        self.stack.items().to_vec()
    }

    fn stack_restore(&mut self, items: Vec<ForthicValue>) {
        self.stack.set_items(items);
    }

    fn module_stack_depth(&self) -> usize {
        self.module_stack.len()
    }

    fn find_variable_value(&self, name: &str) -> Option<ForthicValue> {
        self.load_var(name)
    }

    fn store_var(&mut self, name: String, value: ForthicValue) {
        Interpreter::store_var(self, name, value)
    }

    fn snapshot_lexical_vars(&self) -> IndexMap<String, ForthicValue> {
        Interpreter::snapshot_lexical_vars(self)
    }

    fn execute_block(&mut self, block: &CompiledBlock) -> Result<(), ForthicError> {
        Interpreter::execute_block(self, block)
    }

    fn use_module(&mut self, name: &str, prefix: &str) -> Result<(), ForthicError> {
        let module = self.find_module(name)?.clone();
        // Import into both the app module and its live module_stack clone —
        // the same dual-target invariant as register_module/import_module
        self.app_module.import_module(prefix, &module);
        self.module_stack[0].import_module(prefix, &module);
        Ok(())
    }

    fn before_word_execute(&mut self, word: &dyn Word) -> Result<Option<usize>, ForthicError> {
        Interpreter::before_word_execute(self, word)
    }

    fn after_word_execute(&mut self, word: &dyn Word, step: Option<usize>) {
        Interpreter::after_word_execute(self, word, step)
    }

    fn exec_context(&self) -> Option<&ExecContext> {
        Some(&self.exec_context)
    }

    fn record_trace_detail(&mut self, detail: String) {
        self.pending_trace_detail = Some(detail);
    }

    fn stack_pop(&mut self) -> Result<ForthicValue, ForthicError> {
        self.stack.pop()
    }

    fn stack_pop_raw(&mut self) -> Result<ForthicValue, ForthicError> {
        self.stack.pop_raw()
    }

    fn stack_peek(&self) -> Option<&ForthicValue> {
        self.stack.peek()
    }

    fn cur_module(&self) -> &Module {
        self.module_stack
            .last()
            .expect("Module stack should never be empty")
    }

    fn cur_module_mut(&mut self) -> &mut Module {
        self.module_stack
            .last_mut()
            .expect("Module stack should never be empty")
    }

    fn get_app_module(&self) -> &Module {
        &self.app_module
    }

    fn module_stack_push(&mut self, module: Module) {
        self.module_stack.push(module);
    }

    fn module_stack_pop(&mut self) -> Result<Module, ForthicError> {
        if self.module_stack.len() <= 1 {
            return Err(ForthicError::StackUnderflow {
                forthic: "Cannot pop app module".to_string(),
                location: None,
                cause: None,
            });
        }
        Ok(self.module_stack.pop().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stack_new() {
        let stack = Stack::new();
        assert!(stack.is_empty());
        assert_eq!(stack.len(), 0);
    }

    #[test]
    fn test_stack_push_pop() {
        let mut stack = Stack::new();

        stack.push(ForthicValue::Int(42));
        stack.push(ForthicValue::String("hello".to_string()));

        assert_eq!(stack.len(), 2);
        assert_eq!(
            stack.pop().unwrap(),
            ForthicValue::String("hello".to_string())
        );
        assert_eq!(stack.pop().unwrap(), ForthicValue::Int(42));
        assert!(stack.is_empty());
    }

    #[test]
    fn test_stack_pop_empty() {
        let mut stack = Stack::new();
        assert!(stack.pop().is_err());
    }

    #[test]
    fn test_stack_peek() {
        let mut stack = Stack::new();
        assert!(stack.peek().is_none());

        stack.push(ForthicValue::Int(42));
        assert_eq!(stack.peek(), Some(&ForthicValue::Int(42)));
        assert_eq!(stack.len(), 1); // Peek doesn't remove
    }

    #[test]
    fn test_stack_clear() {
        let mut stack = Stack::new();
        stack.push(ForthicValue::Int(1));
        stack.push(ForthicValue::Int(2));
        stack.push(ForthicValue::Int(3));

        stack.clear();
        assert!(stack.is_empty());
    }

    #[test]
    fn test_stack_get() {
        let mut stack = Stack::new();
        stack.push(ForthicValue::Int(1));
        stack.push(ForthicValue::Int(2));
        stack.push(ForthicValue::Int(3));

        assert_eq!(stack.get(0), Some(&ForthicValue::Int(1)));
        assert_eq!(stack.get(1), Some(&ForthicValue::Int(2)));
        assert_eq!(stack.get(2), Some(&ForthicValue::Int(3)));
        assert_eq!(stack.get(3), None);
    }

    #[test]
    fn test_stack_dup() {
        let mut stack = Stack::new();
        stack.push(ForthicValue::Int(42));

        let dup = stack.dup();
        assert_eq!(stack.len(), dup.len());
        assert_eq!(stack.pop().unwrap(), dup.peek().unwrap().clone());
    }

    #[test]
    fn test_interpreter_new() {
        let interp = Interpreter::new("UTC");
        assert_eq!(interp.get_timezone(), "UTC");
        assert!(interp.get_stack().is_empty());
        assert!(!interp.is_compiling());
    }

    #[test]
    fn test_interpreter_stack_operations() {
        let mut interp = Interpreter::new("UTC");

        interp.stack_push(ForthicValue::Int(42));
        interp.stack_push(ForthicValue::String("test".to_string()));

        assert_eq!(interp.get_stack().len(), 2);
        assert_eq!(
            interp.stack_peek(),
            Some(&ForthicValue::String("test".to_string()))
        );

        assert_eq!(
            interp.stack_pop().unwrap(),
            ForthicValue::String("test".to_string())
        );
        assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Int(42));
    }

    #[test]
    fn test_interpreter_module_stack() {
        let mut interp = Interpreter::new("UTC");

        let module = Module::new("test_module".to_string());
        interp.module_stack_push(module);

        assert_eq!(interp.cur_module().get_name(), "test_module");

        let popped = interp.module_stack_pop().unwrap();
        assert_eq!(popped.get_name(), "test_module");

        // Should be back to app module
        assert_eq!(interp.cur_module().get_name(), "");
    }

    #[test]
    fn test_interpreter_reset() {
        let mut interp = Interpreter::new("UTC");

        interp.stack_push(ForthicValue::Int(42));
        interp.set_compiling(true);
        interp.module_stack_push(Module::new("test".to_string()));

        interp.reset();

        assert!(interp.get_stack().is_empty());
        assert!(!interp.is_compiling());
        assert_eq!(interp.cur_module().get_name(), "");
    }

    #[test]
    fn test_interpreter_compilation_state() {
        let mut interp = Interpreter::new("UTC");

        assert!(!interp.is_compiling());
        assert!(!interp.is_memo_definition());

        interp.set_compiling(true);
        assert!(interp.is_compiling());

        interp.set_memo_definition(true);
        assert!(interp.is_memo_definition());
    }

    #[test]
    fn test_find_literal_word_int() {
        let interp = Interpreter::new("UTC");

        let word = interp.find_literal_word("42");
        assert!(word.is_some());
        assert_eq!(word.unwrap().name(), "42");
    }

    #[test]
    fn test_find_literal_word_float() {
        let interp = Interpreter::new("UTC");

        let word = interp.find_literal_word("3.14");
        assert!(word.is_some());
    }

    #[test]
    fn test_find_literal_word_bool() {
        let interp = Interpreter::new("UTC");

        assert!(interp.find_literal_word("TRUE").is_some());
        assert!(interp.find_literal_word("FALSE").is_some());
    }

    #[test]
    fn test_find_literal_word_time() {
        let interp = Interpreter::new("UTC");

        assert!(interp.find_literal_word("14:30").is_some());
        assert!(interp.find_literal_word("2:30 PM").is_some());
    }

    #[test]
    fn test_find_literal_word_date() {
        let interp = Interpreter::new("UTC");

        assert!(interp.find_literal_word("2023-12-25").is_some());
    }

    #[test]
    fn test_find_literal_word_unknown() {
        let interp = Interpreter::new("UTC");

        assert!(interp.find_literal_word("GARBAGE").is_none());
        assert!(interp.find_literal_word("not-a-literal").is_none());
    }

    #[test]
    fn test_register_custom_literal_handler() {
        let mut interp = Interpreter::new("UTC");

        // Custom handler for hex numbers
        fn to_hex(s: &str) -> Option<ForthicValue> {
            if s.starts_with("0x") || s.starts_with("0X") {
                i64::from_str_radix(&s[2..], 16).ok().map(ForthicValue::Int)
            } else {
                None
            }
        }

        interp.register_literal_handler(Box::new(to_hex));

        // Should now recognize hex numbers
        let word = interp.find_literal_word("0xFF");
        assert!(word.is_some());
        assert_eq!(word.unwrap().name(), "0xFF");

        // Should still recognize regular literals
        assert!(interp.find_literal_word("42").is_some());
    }

    #[test]
    fn test_literal_handler_order() {
        let interp = Interpreter::new("UTC");

        // Float handler should be checked before int handler
        // So "3.14" should be recognized as float, not fail as int
        let word = interp.find_literal_word("3.14");
        assert!(word.is_some());

        // Integer should still work
        let word = interp.find_literal_word("42");
        assert!(word.is_some());
    }

    // ========================================
    // Integration Tests
    // ========================================

    #[test]
    fn test_run_simple_literals() {
        let mut interp = Interpreter::new("UTC");

        // Push some literals onto the stack
        interp.run("42 3.25 TRUE 'hello'").unwrap();

        // Check stack contents
        assert_eq!(interp.get_stack().len(), 4);
        assert_eq!(
            interp.stack_pop().unwrap(),
            ForthicValue::String("hello".to_string())
        );
        assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Bool(true));
        assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Float(3.25));
        assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Int(42));
    }

    #[test]
    fn test_run_array_construction() {
        let mut interp = Interpreter::new("UTC");

        // Build an array
        interp.run("[1 2 3]").unwrap();

        // Check that we have one item on the stack (the array)
        assert_eq!(interp.get_stack().len(), 1);

        let arr = interp.stack_pop().unwrap();
        if let ForthicValue::Array(items) = arr {
            assert_eq!(items.len(), 3);
            assert_eq!(items[0], ForthicValue::Int(1));
            assert_eq!(items[1], ForthicValue::Int(2));
            assert_eq!(items[2], ForthicValue::Int(3));
        } else {
            panic!("Expected array");
        }
    }

    #[test]
    fn test_run_nested_arrays() {
        let mut interp = Interpreter::new("UTC");

        // Build nested arrays
        interp.run("[[1 2] [3 4]]").unwrap();

        assert_eq!(interp.get_stack().len(), 1);

        let outer = interp.stack_pop().unwrap();
        if let ForthicValue::Array(outer_items) = outer {
            assert_eq!(outer_items.len(), 2);

            if let ForthicValue::Array(inner1) = &outer_items[0] {
                assert_eq!(inner1.len(), 2);
                assert_eq!(inner1[0], ForthicValue::Int(1));
                assert_eq!(inner1[1], ForthicValue::Int(2));
            } else {
                panic!("Expected inner array");
            }

            if let ForthicValue::Array(inner2) = &outer_items[1] {
                assert_eq!(inner2.len(), 2);
                assert_eq!(inner2[0], ForthicValue::Int(3));
                assert_eq!(inner2[1], ForthicValue::Int(4));
            } else {
                panic!("Expected inner array");
            }
        } else {
            panic!("Expected outer array");
        }
    }

    #[test]
    fn test_run_simple_definition() {
        let mut interp = Interpreter::new("UTC");

        // Define a word that pushes 42
        interp.run(": FORTY-TWO 42 ;").unwrap();

        // Execute the word
        interp.run("FORTY-TWO").unwrap();

        assert_eq!(interp.get_stack().len(), 1);
        assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Int(42));
    }

    #[test]
    fn test_run_definition_with_multiple_values() {
        let mut interp = Interpreter::new("UTC");

        // Define a word that pushes multiple values
        interp.run(": NUMS 1 2 3 ;").unwrap();

        // Execute the word
        interp.run("NUMS").unwrap();

        assert_eq!(interp.get_stack().len(), 3);
        assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Int(3));
        assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Int(2));
        assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Int(1));
    }

    #[test]
    fn test_run_comments() {
        let mut interp = Interpreter::new("UTC");

        // Comments should be ignored
        interp.run("42 # This is a comment\n3.25").unwrap();

        assert_eq!(interp.get_stack().len(), 2);
        assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Float(3.25));
        assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Int(42));
    }

    #[test]
    fn test_run_unknown_word_error() {
        let mut interp = Interpreter::new("UTC");

        // Should get an error for unknown word
        let result = interp.run("UNKNOWN-WORD");
        assert!(result.is_err());

        if let Err(ForthicError::UnknownWord { word, .. }) = result {
            assert_eq!(word, "UNKNOWN-WORD");
        } else {
            panic!("Expected UnknownWord error");
        }
    }

    #[test]
    fn test_run_missing_semicolon_error() {
        let mut interp = Interpreter::new("UTC");

        // Should get an error for unclosed definition
        let result = interp.run(": UNCLOSED 42");
        assert!(result.is_err());

        if let Err(ForthicError::MissingSemicolon { .. }) = result {
            // Expected
        } else {
            panic!("Expected MissingSemicolon error");
        }
    }

    #[test]
    fn test_run_extra_semicolon_error() {
        let mut interp = Interpreter::new("UTC");

        // Should get an error for extra semicolon
        let result = interp.run("42 ;");
        assert!(result.is_err());

        if let Err(ForthicError::ExtraSemicolon { .. }) = result {
            // Expected
        } else {
            panic!("Expected ExtraSemicolon error");
        }
    }

    // ========================================
    // Phase 4.5 Tests: Module and String Execution
    // ========================================

    #[test]
    fn test_run_module_code() {
        let mut interp = Interpreter::new("UTC");

        // Create a module with code that defines a word
        let module =
            Module::new_with_code("test_module".to_string(), ": MODULE-WORD 99 ;".to_string());

        // Run the module's code
        interp.run_module_code(&module).unwrap();

        // After running, the word should NOT be in the app module (not imported)
        assert!(interp.cur_module().find_word("MODULE-WORD").is_none());

        // To actually access the module's words, we'd need to import it or register it
        // The run_module_code just executes the code in the module's context
    }

    #[test]
    fn test_run_module_code_with_error() {
        let mut interp = Interpreter::new("UTC");

        // Create a module with invalid code
        let module = Module::new_with_code(
            "bad_module".to_string(),
            ": UNCLOSED 42".to_string(), // Missing semicolon
        );

        // Should get a Module error wrapping the MissingSemicolon error
        let result = interp.run_module_code(&module);
        assert!(result.is_err());

        if let Err(ForthicError::Module { module_name, .. }) = result {
            assert_eq!(module_name, "bad_module");
        } else {
            panic!("Expected Module error");
        }
    }

    #[test]
    fn test_register_module() {
        let mut interp = Interpreter::new("UTC");

        // Create and register a module
        let mut module = Module::new("my_module".to_string());
        let word = Arc::new(PushValueWord::new(
            "TEST_WORD".to_string(),
            ForthicValue::Int(42),
        ));
        module.add_word(word);

        interp.register_module(module.clone());

        // Module should now be registered in app module
        assert!(interp.get_app_module().find_module("my_module").is_some());
    }

    #[test]
    fn test_module_with_definitions() {
        let mut interp = Interpreter::new("UTC");

        // Create a module with multiple simple definitions
        let module = Module::new_with_code(
            "numbers".to_string(),
            ": FORTY-TWO 42 ; : NINETY-NINE 99 ;".to_string(),
        );

        // Run the module's code - should not error with simple literals
        interp.run_module_code(&module).unwrap();

        // The module executed successfully (no errors)
        // Note: Words are defined in a clone of the module that gets popped
    }

    // ========================================
    // Phase 4.6 Tests: Module Import/Export
    // ========================================

    #[test]
    fn test_find_module() {
        let mut interp = Interpreter::new("UTC");

        // Register a module
        let module = Module::new("test_module".to_string());
        interp.register_module(module);

        // Should be able to find it
        assert!(interp.find_module("test_module").is_ok());

        // Should get error for unknown module
        assert!(interp.find_module("unknown").is_err());
    }

    #[test]
    fn test_import_module_unprefixed() {
        let mut interp = Interpreter::new("UTC");

        // Create a module with an exportable word
        let mut module = Module::new("math".to_string());
        let word = Arc::new(PushValueWord::new(
            "PI".to_string(),
            ForthicValue::Float(std::f64::consts::PI),
        ));
        module.add_exportable_word(word);

        // Import without prefix
        interp.import_module(module, "");

        // Word should be accessible directly
        assert!(interp.get_app_module().find_word("PI").is_some());
    }

    #[test]
    fn test_imported_word_is_runnable() {
        // Regression: import_module used to mutate only app_module, while
        // run() resolves words via module_stack, whose bottom entry is a
        // clone taken at construction — imported words were unrunnable.
        let mut interp = Interpreter::new("UTC");

        let mut module = Module::new("math".to_string());
        let word = Arc::new(PushValueWord::new(
            "PI".to_string(),
            ForthicValue::Float(std::f64::consts::PI),
        ));
        module.add_exportable_word(word);
        interp.import_module(module, "");

        interp.run("PI").unwrap();
        assert_eq!(interp.get_stack().len(), 1);

        // And the import survives a reset
        interp.reset();
        interp.run("PI").unwrap();
        assert_eq!(interp.get_stack().len(), 1);
    }

    #[test]
    fn test_standard_interpreter_runs_stdlib_words() {
        let mut interp = Interpreter::standard("UTC");
        interp.run("5 3 + 2 * 16 ==").unwrap();
        let result = interp.get_stack_mut().pop().unwrap();
        assert_eq!(result, ForthicValue::Bool(true));
    }

    #[test]
    fn test_import_module_prefixed() {
        let mut interp = Interpreter::new("UTC");

        // Create a module with an exportable word
        let mut module = Module::new("math".to_string());
        let word = Arc::new(PushValueWord::new(
            "PI".to_string(),
            ForthicValue::Float(std::f64::consts::PI),
        ));
        module.add_exportable_word(word);

        // Import with prefix
        interp.import_module(module, "m");

        // Word should be accessible with prefix
        assert!(interp.get_app_module().find_word("m.PI").is_some());

        // But not without prefix
        assert!(interp.get_app_module().find_word("PI").is_none());
    }

    #[test]
    fn test_import_modules() {
        let mut interp = Interpreter::new("UTC");

        // Create two modules
        let mut module1 = Module::new("mod1".to_string());
        module1.add_exportable_word(Arc::new(PushValueWord::new(
            "WORD1".to_string(),
            ForthicValue::Int(1),
        )));

        let mut module2 = Module::new("mod2".to_string());
        module2.add_exportable_word(Arc::new(PushValueWord::new(
            "WORD2".to_string(),
            ForthicValue::Int(2),
        )));

        // Import both modules
        interp.import_modules(vec![module1, module2]);

        // Both words should be accessible
        assert!(interp.get_app_module().find_word("WORD1").is_some());
        assert!(interp.get_app_module().find_word("WORD2").is_some());
    }

    #[test]
    fn test_module_registration_and_lookup() {
        let mut interp = Interpreter::new("UTC");

        // Create and register a module
        let mut module = Module::new("test".to_string());
        module.add_exportable_word(Arc::new(PushValueWord::new(
            "TEST_WORD".to_string(),
            ForthicValue::String("test".to_string()),
        )));

        interp.register_module(module);

        // Module should be findable
        let found = interp.find_module("test").unwrap();
        assert_eq!(found.get_name(), "test");

        // Should be registered in app module
        assert!(interp.get_app_module().find_module("test").is_some());
    }

    // ========================================
    // Phase 4.7 Tests: Utility Methods
    // ========================================

    #[test]
    fn test_set_stack() {
        let mut interp = Interpreter::new("UTC");

        // Push some values
        interp.stack_push(ForthicValue::Int(1));
        interp.stack_push(ForthicValue::Int(2));
        assert_eq!(interp.get_stack().len(), 2);

        // Create a new stack and set it
        let mut new_stack = Stack::new();
        new_stack.push(ForthicValue::String("hello".to_string()));
        new_stack.push(ForthicValue::Bool(true));

        interp.set_stack(new_stack);

        // Stack should be replaced
        assert_eq!(interp.get_stack().len(), 2);
        assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Bool(true));
        assert_eq!(
            interp.stack_pop().unwrap(),
            ForthicValue::String("hello".to_string())
        );
    }

    #[test]
    fn test_get_tokenizer() {
        let mut interp = Interpreter::new("UTC");

        // No tokenizer initially
        assert!(interp.get_tokenizer().is_none());

        // Run some code (which pushes a tokenizer)
        interp.run("42").unwrap();

        // Still none after run completes (tokenizer is popped)
        assert!(interp.get_tokenizer().is_none());
    }

    #[test]
    fn test_get_top_input_string() {
        let interp = Interpreter::new("UTC");

        // Empty initially
        assert_eq!(interp.get_top_input_string(), "");

        // We can't easily test this with the current API since run() pops the tokenizer
        // This method is mainly useful during execution for error messages
    }

    #[test]
    fn test_tokenizer_access_during_execution() {
        // This test verifies that tokenizer methods work conceptually
        // In practice, they're used internally during word execution
        let mut interp = Interpreter::new("UTC");

        // Create a simple definition
        interp.run(": TEST 42 ;").unwrap();

        // Execute the definition
        interp.run("TEST").unwrap();

        // Should have the value on the stack
        assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Int(42));
    }

    #[test]
    fn test_stack_manipulation() {
        let mut interp = Interpreter::new("UTC");

        // Test stack_push
        interp.stack_push(ForthicValue::Int(10));
        interp.stack_push(ForthicValue::Int(20));
        interp.stack_push(ForthicValue::Int(30));

        // Test get_stack
        assert_eq!(interp.get_stack().len(), 3);

        // Test stack_peek
        assert_eq!(interp.stack_peek(), Some(&ForthicValue::Int(30)));

        // Test stack_pop
        assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Int(30));
        assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Int(20));
        assert_eq!(interp.get_stack().len(), 1);

        // Test get_stack_mut
        interp.get_stack_mut().clear();
        assert_eq!(interp.get_stack().len(), 0);
    }
}
