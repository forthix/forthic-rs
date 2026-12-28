use forthic::literals::ForthicValue;
use forthic::module::{InterpreterContext, Module};
use forthic::modules::standard::CoreModule;
use indexmap::IndexMap;

// Mock interpreter context for testing
struct MockContext {
    stack: Vec<ForthicValue>,
    module: Module,
    vars: IndexMap<String, ForthicValue>,
}

impl MockContext {
    fn new() -> Self {
        Self {
            stack: Vec::new(),
            module: Module::new("test".to_string()),
            vars: IndexMap::new(),
        }
    }
}

impl InterpreterContext for MockContext {
    fn stack_push(&mut self, value: ForthicValue) {
        self.stack.push(value);
    }

    // @ is a read-only lookup via this hook (the trait default returns
    // None, which would make every fetch an UnknownVariable error)
    fn find_variable_value(&self, name: &str) -> Option<ForthicValue> {
        self.vars.get(name).cloned()
    }

    fn store_var(&mut self, name: String, value: ForthicValue) {
        self.vars.insert(name, value);
    }

    fn stack_pop_raw(&mut self) -> Result<ForthicValue, forthic::ForthicError> {
        self.stack
            .pop()
            .ok_or(forthic::ForthicError::StackUnderflow {
                forthic: "test".to_string(),
                location: None,
                cause: None,
            })
    }

    fn stack_pop(&mut self) -> Result<ForthicValue, forthic::ForthicError> {
        self.stack_pop_raw().map(ForthicValue::unwrap_dot_symbol)
    }

    fn stack_peek(&self) -> Option<&ForthicValue> {
        self.stack.last()
    }

    fn cur_module(&self) -> &Module {
        &self.module
    }

    fn cur_module_mut(&mut self) -> &mut Module {
        &mut self.module
    }

    fn get_app_module(&self) -> &Module {
        &self.module
    }

    fn module_stack_push(&mut self, _module: Module) {}

    fn module_stack_pop(&mut self) -> Result<Module, forthic::ForthicError> {
        Err(forthic::ForthicError::StackUnderflow {
            forthic: "test".to_string(),
            location: None,
            cause: None,
        })
    }
}

// Stack Operation Tests

#[test]
fn test_drop() {
    let module = CoreModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("DROP").unwrap();
    ctx.stack.push(ForthicValue::Int(5));
    ctx.stack.push(ForthicValue::Int(10));
    word.execute(&mut ctx).unwrap();

    assert_eq!(ctx.stack.len(), 1);
    assert_eq!(ctx.stack.pop(), Some(ForthicValue::Int(5)));
}

#[test]
fn test_dup() {
    let module = CoreModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("DUP").unwrap();
    ctx.stack.push(ForthicValue::Int(42));
    word.execute(&mut ctx).unwrap();

    assert_eq!(ctx.stack.len(), 2);
    assert_eq!(ctx.stack.pop(), Some(ForthicValue::Int(42)));
    assert_eq!(ctx.stack.pop(), Some(ForthicValue::Int(42)));
}

#[test]
fn test_swap() {
    let module = CoreModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("SWAP").unwrap();
    ctx.stack.push(ForthicValue::Int(1));
    ctx.stack.push(ForthicValue::Int(2));
    word.execute(&mut ctx).unwrap();

    assert_eq!(ctx.stack.pop(), Some(ForthicValue::Int(1)));
    assert_eq!(ctx.stack.pop(), Some(ForthicValue::Int(2)));
}

// Lexical Variable Tests (STORE / LOAD)

#[test]
fn test_store_and_load() {
    let module = CoreModule::new();
    let mut ctx = MockContext::new();

    // Store value
    let store_word = module.module().find_word("STORE").unwrap();
    ctx.stack.push(ForthicValue::Int(42));
    ctx.stack.push(ForthicValue::DotSymbol("count".to_string()));
    store_word.execute(&mut ctx).unwrap();

    // Load value
    let load_word = module.module().find_word("LOAD").unwrap();
    ctx.stack.push(ForthicValue::DotSymbol("count".to_string()));
    load_word.execute(&mut ctx).unwrap();

    assert_eq!(ctx.stack.pop(), Some(ForthicValue::Int(42)));
}

#[test]
fn test_invalid_variable_name() {
    let module = CoreModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("STORE").unwrap();
    ctx.stack.push(ForthicValue::Int(1));
    ctx.stack
        .push(ForthicValue::DotSymbol("__invalid".to_string()));

    let result = word.execute(&mut ctx);
    assert!(result.is_err());
}

// Control Flow Tests

#[test]
fn test_null() {
    let module = CoreModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("NULL").unwrap();
    word.execute(&mut ctx).unwrap();

    assert_eq!(ctx.stack.pop(), Some(ForthicValue::Null));
}

#[test]
fn test_default_with_null() {
    let module = CoreModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("DEFAULT").unwrap();
    ctx.stack.push(ForthicValue::Null);
    ctx.stack.push(ForthicValue::Int(99));
    word.execute(&mut ctx).unwrap();

    assert_eq!(ctx.stack.pop(), Some(ForthicValue::Int(99)));
}

#[test]
fn test_default_with_value() {
    let module = CoreModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("DEFAULT").unwrap();
    ctx.stack.push(ForthicValue::Int(42));
    ctx.stack.push(ForthicValue::Int(99));
    word.execute(&mut ctx).unwrap();

    assert_eq!(ctx.stack.pop(), Some(ForthicValue::Int(42)));
}

#[test]
fn test_default_with_empty_string() {
    let module = CoreModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("DEFAULT").unwrap();
    ctx.stack.push(ForthicValue::String("".to_string()));
    ctx.stack.push(ForthicValue::String("default".to_string()));
    word.execute(&mut ctx).unwrap();

    assert_eq!(
        ctx.stack.pop(),
        Some(ForthicValue::String("default".to_string()))
    );
}

// Options Tests

#[test]
fn test_to_options() {
    let module = CoreModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("~>").unwrap();
    ctx.stack.push(ForthicValue::Array(vec![
        ForthicValue::String("key1".to_string()),
        ForthicValue::Int(42),
        ForthicValue::String("key2".to_string()),
        ForthicValue::Bool(true),
    ]));
    word.execute(&mut ctx).unwrap();

    // Verify we got a WordOptions value
    let result = ctx.stack.pop();
    assert!(matches!(result, Some(ForthicValue::WordOptions(_))));
}

#[test]
fn test_to_options_invalid() {
    let module = CoreModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("~>").unwrap();
    ctx.stack.push(ForthicValue::Int(42));
    word.execute(&mut ctx).unwrap();

    assert_eq!(ctx.stack.pop(), Some(ForthicValue::Null));
}

#[test]
fn test_to_options_accepts_record_literal() {
    let mut interp = forthic::Interpreter::standard("UTC");
    interp
        .run("{ .a 1 .b 2 } ( SWAP .k STORE 10 + ) { .with_key TRUE } ~> MAP")
        .unwrap();
    let result = interp.stack_pop().unwrap();
    match result {
        ForthicValue::Record(map) => {
            assert_eq!(map.get("a"), Some(&ForthicValue::Int(11)));
            assert_eq!(map.get("b"), Some(&ForthicValue::Int(12)));
        }
        other => panic!("expected Record, got {other:?}"),
    }
}

#[test]
fn test_compile_time_hints_for_scrubbed_words() {
    let interp = forthic::Interpreter::standard("UTC");
    for (word, expected_substr) in [
        ("REC", "FROM-ENTRIES"),
        ("BY-FIELD", "INDEX-BY"),
        ("SORT-U", "SORT UNIQUE"),
        ("DATE>INT", "TO-STRING"),
        (">TIMESTAMP", "TO-STRING"),
        ("TIMESTAMP>DATETIME", "TO-DATETIME"),
        ("LINES", "SPLIT"),
        ("DATE-TO-STRING", "TO-STRING"),
    ] {
        let err = interp.compile(word).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains(expected_substr),
            "expected compile hint for '{word}' to mention '{expected_substr}', got: {msg}"
        );
    }
}

#[test]
fn test_fail_raises_catchable_error_and_legacy_error_hints() {
    let mut interp = forthic::Interpreter::standard("UTC");

    // Direct FAIL raises error with message
    let err = interp.run(r#""conflict" FAIL"#).unwrap_err();
    assert!(err.to_string().contains("conflict"), "got: {err}");

    // Catchable by TRY
    let mut interp2 = forthic::Interpreter::standard("UTC");
    interp2.run(r#"( "boom" FAIL ) TRY ERROR?"#).unwrap();
    assert_eq!(interp2.stack_pop().unwrap(), ForthicValue::Bool(true));

    // Guarded with WHEN
    let mut interp3 = forthic::Interpreter::standard("UTC");
    interp3
        .run(r#"TRUE ( "invalid input" FAIL ) WHEN"#)
        .unwrap_err();

    // Compile-time hints for ERROR / THROW / RAISE / PANIC
    let interp4 = forthic::Interpreter::standard("UTC");
    for word in ["ERROR", "THROW", "RAISE", "PANIC"] {
        let msg = interp4.compile(word).unwrap_err().to_string();
        assert!(
            msg.contains("FAIL"),
            "expected hint for '{word}' to mention FAIL, got: {msg}"
        );
    }

    // Compile-time hints for cross-language operators =, &&, ||
    for (word, expected) in [
        (
            "=",
            "use '==' for equality or 'val .name STORE' for assignment",
        ),
        ("&&", "use 'AND'"),
        ("||", "use 'OR'"),
    ] {
        let msg = interp4.compile(word).unwrap_err().to_string();
        assert!(
            msg.contains(expected),
            "expected hint for '{word}' to contain '{expected}', got: {msg}"
        );
    }
}
