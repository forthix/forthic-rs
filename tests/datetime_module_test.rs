use chrono::{Datelike, NaiveDate, NaiveTime, Timelike};
use forthic::literals::ForthicValue;
use forthic::module::{InterpreterContext, Module};
use forthic::modules::standard::DateTimeModule;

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

// Current Tests

#[test]
fn test_today() {
    let module = DateTimeModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("TODAY").unwrap();
    word.execute(&mut ctx).unwrap();

    let result = ctx.stack.pop().unwrap();
    assert!(matches!(result, ForthicValue::Date(_)));
}

#[test]
fn test_now() {
    let module = DateTimeModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("NOW").unwrap();
    word.execute(&mut ctx).unwrap();

    let result = ctx.stack.pop().unwrap();
    assert!(matches!(result, ForthicValue::DateTime(_)));
}

// Conversion To Tests

#[test]
fn test_to_time_from_string() {
    let module = DateTimeModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("TO-TIME").unwrap();
    ctx.stack.push(ForthicValue::String("14:30".to_string()));
    word.execute(&mut ctx).unwrap();

    let result = ctx.stack.pop().unwrap();
    if let ForthicValue::Time(t) = result {
        assert_eq!(t.hour(), 14);
        assert_eq!(t.minute(), 30);
    } else {
        panic!("Expected time");
    }
}

#[test]
fn test_to_time_am_pm() {
    let module = DateTimeModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("TO-TIME").unwrap();
    ctx.stack.push(ForthicValue::String("2:30 PM".to_string()));
    word.execute(&mut ctx).unwrap();

    let result = ctx.stack.pop().unwrap();
    if let ForthicValue::Time(t) = result {
        assert_eq!(t.hour(), 14);
        assert_eq!(t.minute(), 30);
    } else {
        panic!("Expected time");
    }
}

#[test]
fn test_to_date_from_string() {
    let module = DateTimeModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("TO-DATE").unwrap();
    ctx.stack
        .push(ForthicValue::String("2024-01-15".to_string()));
    word.execute(&mut ctx).unwrap();

    let result = ctx.stack.pop().unwrap();
    if let ForthicValue::Date(d) = result {
        assert_eq!(d.year(), 2024);
        assert_eq!(d.month(), 1);
        assert_eq!(d.day(), 15);
    } else {
        panic!("Expected date");
    }
}

#[test]
fn test_to_datetime_from_timestamp() {
    let module = DateTimeModule::new();
    let mut ctx = MockContext::new();

    let word = module.module().find_word("TO-DATETIME").unwrap();
    ctx.stack.push(ForthicValue::Int(1700000000)); // Unix timestamp
    word.execute(&mut ctx).unwrap();

    let result = ctx.stack.pop().unwrap();
    assert!(matches!(result, ForthicValue::DateTime(_)));
}

#[test]
fn test_at_combine_date_and_time() {
    let module = DateTimeModule::new();
    let mut ctx = MockContext::new();

    let date = NaiveDate::from_ymd_opt(2024, 1, 15).unwrap();
    let time = NaiveTime::from_hms_opt(14, 30, 0).unwrap();

    let word = module.module().find_word("AT").unwrap();
    ctx.stack.push(ForthicValue::Date(date));
    ctx.stack.push(ForthicValue::Time(time));
    word.execute(&mut ctx).unwrap();

    let result = ctx.stack.pop().unwrap();
    assert!(matches!(result, ForthicValue::DateTime(_)));
}

// Conversion From Tests




// Timestamp Tests



// Date Math Tests

#[test]
fn test_add_days() {
    let module = DateTimeModule::new();
    let mut ctx = MockContext::new();

    let date = NaiveDate::from_ymd_opt(2024, 1, 15).unwrap();

    let word = module.module().find_word("ADD-DAYS").unwrap();
    ctx.stack.push(ForthicValue::Date(date));
    ctx.stack.push(ForthicValue::Int(7));
    word.execute(&mut ctx).unwrap();

    let result = ctx.stack.pop().unwrap();
    if let ForthicValue::Date(d) = result {
        assert_eq!(d.year(), 2024);
        assert_eq!(d.month(), 1);
        assert_eq!(d.day(), 22);
    } else {
        panic!("Expected date");
    }
}

#[test]
fn test_add_negative_days() {
    let module = DateTimeModule::new();
    let mut ctx = MockContext::new();

    let date = NaiveDate::from_ymd_opt(2024, 1, 15).unwrap();

    let word = module.module().find_word("ADD-DAYS").unwrap();
    ctx.stack.push(ForthicValue::Date(date));
    ctx.stack.push(ForthicValue::Int(-5));
    word.execute(&mut ctx).unwrap();

    let result = ctx.stack.pop().unwrap();
    if let ForthicValue::Date(d) = result {
        assert_eq!(d.year(), 2024);
        assert_eq!(d.month(), 1);
        assert_eq!(d.day(), 10);
    } else {
        panic!("Expected date");
    }
}

#[test]
fn test_days_between() {
    // Classic SUBTRACT-DATES dropped in Batch 5; DAYS-BETWEEN is the same
    // handler (same operand order, same sign)
    let module = DateTimeModule::new();
    let mut ctx = MockContext::new();

    let date1 = NaiveDate::from_ymd_opt(2024, 1, 22).unwrap();
    let date2 = NaiveDate::from_ymd_opt(2024, 1, 15).unwrap();

    let word = module.module().find_word("DAYS-BETWEEN").unwrap();
    ctx.stack.push(ForthicValue::Date(date1));
    ctx.stack.push(ForthicValue::Date(date2));
    word.execute(&mut ctx).unwrap();

    assert_eq!(ctx.stack.pop(), Some(ForthicValue::Int(7)));
}

#[test]
fn test_days_between_negative() {
    let module = DateTimeModule::new();
    let mut ctx = MockContext::new();

    let date1 = NaiveDate::from_ymd_opt(2024, 1, 15).unwrap();
    let date2 = NaiveDate::from_ymd_opt(2024, 1, 22).unwrap();

    let word = module.module().find_word("DAYS-BETWEEN").unwrap();
    ctx.stack.push(ForthicValue::Date(date1));
    ctx.stack.push(ForthicValue::Date(date2));
    word.execute(&mut ctx).unwrap();

    assert_eq!(ctx.stack.pop(), Some(ForthicValue::Int(-7)));
}

// Round-trip Tests


