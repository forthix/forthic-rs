use forthic::literals::ForthicValue;
use forthic::module::{InterpreterContext, Module};
use forthic::modules::standard::RecordModule;
use indexmap::IndexMap;

// Mock interpreter context for testing
struct MockContext {
    stack: Vec<ForthicValue>,
    module: Module,
}

impl MockContext {
    fn new() -> Self {
        Self {
            stack: Vec::new(),
            module: Module::new("test".to_string()),
        }
    }
}

impl InterpreterContext for MockContext {
    fn stack_push(&mut self, value: ForthicValue) {
        self.stack.push(value);
    }

    fn stack_pop(&mut self) -> Result<ForthicValue, forthic::ForthicError> {
        self.stack
            .pop()
            .ok_or(forthic::ForthicError::StackUnderflow {
                forthic: "test".to_string(),
                location: None,
                cause: None,
            })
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

// Core Tests


#[test]
fn test_get() {
    let module = RecordModule::new();
    let mut ctx = MockContext::new();

    let mut rec = IndexMap::new();
    rec.insert("name".to_string(), ForthicValue::String("Bob".to_string()));
    rec.insert("age".to_string(), ForthicValue::Int(25));

    let word = module.module().find_word("GET").unwrap();
    ctx.stack.push(ForthicValue::Record(rec));
    ctx.stack.push(ForthicValue::String("name".to_string()));
    word.execute(&mut ctx).unwrap();

    assert_eq!(
        ctx.stack.pop(),
        Some(ForthicValue::String("Bob".to_string()))
    );
}

#[test]
fn test_get_nested() {
    let module = RecordModule::new();
    let mut ctx = MockContext::new();

    let mut inner_rec = IndexMap::new();
    inner_rec.insert("city".to_string(), ForthicValue::String("NYC".to_string()));

    let mut rec = IndexMap::new();
    rec.insert("address".to_string(), ForthicValue::Record(inner_rec));

    let word = module.module().find_word("GET").unwrap();
    ctx.stack.push(ForthicValue::Record(rec));
    ctx.stack.push(ForthicValue::Array(vec![
        ForthicValue::String("address".to_string()),
        ForthicValue::String("city".to_string()),
    ]));
    word.execute(&mut ctx).unwrap();

    assert_eq!(
        ctx.stack.pop(),
        Some(ForthicValue::String("NYC".to_string()))
    );
}

#[test]
fn test_set() {
    let module = RecordModule::new();
    let mut ctx = MockContext::new();

    let mut rec = IndexMap::new();
    rec.insert(
        "name".to_string(),
        ForthicValue::String("Alice".to_string()),
    );

    // Uniform `container path value SET` order
    let word = module.module().find_word("SET").unwrap();
    ctx.stack.push(ForthicValue::Record(rec));
    ctx.stack.push(ForthicValue::String("age".to_string()));
    ctx.stack.push(ForthicValue::Int(30));
    word.execute(&mut ctx).unwrap();

    let result = ctx.stack.pop().unwrap();
    if let ForthicValue::Record(rec) = result {
        assert_eq!(rec.get("age"), Some(&ForthicValue::Int(30)));
        assert_eq!(
            rec.get("name"),
            Some(&ForthicValue::String("Alice".to_string()))
        );
    } else {
        panic!("Expected record");
    }
}

// Transform Tests

#[test]
fn test_relabel_is_cut() {
    let module = RecordModule::new();
    assert!(module.module().find_word("RELABEL").is_none());
}


#[test]
fn test_classic_rec_defaults_is_gone() {
    // Classic REC-DEFAULTS dropped in favor of MERGE (defaults input MERGE).
    // Migration note: REC-DEFAULTS also overrode explicit NULL/"" values,
    // which MERGE keeps — filter those first if that behavior is needed.
    let module = RecordModule::new();
    assert!(module.module().find_word("REC-DEFAULTS").is_none());
    assert!(module.module().find_word("MERGE").is_some());
}

#[test]
fn test_classic_del_is_gone() {
    let module = RecordModule::new();
    assert!(module.module().find_word("<DEL").is_none());
    assert!(module.module().find_word("DELETE").is_none());
    assert!(module.module().find_word("DEL").is_some());
}

// Access Tests

#[test]
fn test_keys() {
    let module = RecordModule::new();
    let mut ctx = MockContext::new();

    let mut rec = IndexMap::new();
    rec.insert(
        "name".to_string(),
        ForthicValue::String("Alice".to_string()),
    );
    rec.insert("age".to_string(), ForthicValue::Int(30));

    let word = module.module().find_word("KEYS").unwrap();
    ctx.stack.push(ForthicValue::Record(rec));
    word.execute(&mut ctx).unwrap();

    let result = ctx.stack.pop().unwrap();
    if let ForthicValue::Array(keys) = result {
        assert_eq!(keys.len(), 2);
        // Keys might be in any order
        assert!(keys.contains(&ForthicValue::String("name".to_string())));
        assert!(keys.contains(&ForthicValue::String("age".to_string())));
    } else {
        panic!("Expected array");
    }
}

#[test]
fn test_values() {
    let module = RecordModule::new();
    let mut ctx = MockContext::new();

    let mut rec = IndexMap::new();
    rec.insert("a".to_string(), ForthicValue::Int(1));
    rec.insert("b".to_string(), ForthicValue::Int(2));

    let word = module.module().find_word("VALUES").unwrap();
    ctx.stack.push(ForthicValue::Record(rec));
    word.execute(&mut ctx).unwrap();

    let result = ctx.stack.pop().unwrap();
    if let ForthicValue::Array(values) = result {
        assert_eq!(values.len(), 2);
        // Values might be in any order
        assert!(values.contains(&ForthicValue::Int(1)));
        assert!(values.contains(&ForthicValue::Int(2)));
    } else {
        panic!("Expected array");
    }
}

#[test]
fn test_set_reversed_arg_guard_and_dot_symbol_paths() {
    let mut interp = forthic::Interpreter::standard("UTC");

    // Reversed args: `{ .role "user" } "admin" .role SET` triggers the exact guiding error
    let err = interp
        .run(r#"{ .role "user" } "admin" .role SET"#)
        .unwrap_err();
    assert!(
        err.to_string().contains(
            "Reversed arguments to SET: put .path before value (e.g. { .role \"user\" } .role \"admin\" SET)"
        ),
        "got: {err}"
    );

    // Canonical .field order succeeds
    let mut interp2 = forthic::Interpreter::standard("UTC");
    interp2
        .run(r#"{ .role "user" } .role "admin" SET .role GET"#)
        .unwrap();
    assert_eq!(
        interp2.stack_pop().unwrap(),
        ForthicValue::String("admin".into())
    );

    // Dynamic string and array paths continue to succeed
    let mut interp3 = forthic::Interpreter::standard("UTC");
    interp3
        .run(r#"{ .role "user" } "role" "admin" SET ["a.b" 0] 42 SET ["a.b" 0] GET"#)
        .unwrap();
    assert_eq!(interp3.stack_pop().unwrap(), ForthicValue::Int(42));
}
