//! Milestone 1.2 (Micro-Commit 3) tests: `# requires:` header parsing,
//! compile-before-run (`Interpreter::compile`), nested static `( ... )` blocks,
//! automatic lexical `.vars` capture & child-frame isolation, and mandatory
//! host-module prefixing.
#![allow(clippy::result_large_err)]

use forthic::errors::ForthicError;
use forthic::interpreter::{parse_requires, Interpreter};
use forthic::literals::ForthicValue;
use forthic::module::{InterpreterContext, Module, ModuleWord};
use forthic::policy::{Capability, CapabilitySet, WordProperties};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[test]
fn parse_requires_extracts_and_deduplicates_headers() {
    let code = r#"
# requires: git, github, fs
# some ordinary comment
# requires: fs, llm
14 git.LOG
"#;
    assert_eq!(parse_requires(code), vec!["git", "github", "fs", "llm"]);
}

#[test]
fn compile_does_not_execute_and_exposes_nested_block_capabilities() {
    static EXECUTED: AtomicBool = AtomicBool::new(false);

    fn read_handler(ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        EXECUTED.store(true, Ordering::SeqCst);
        ctx.stack_push(ForthicValue::String("data".to_string()));
        Ok(())
    }

    let mut interp = Interpreter::standard("UTC");
    let mut fs_mod = Module::new("fs".to_string());
    fs_mod.add_exportable_word(Arc::new(
        ModuleWord::new("READ".to_string(), read_handler)
            .with_capabilities(CapabilitySet::singleton(Capability::FsRead(PathBuf::from(
                "issues/",
            ))))
            .with_properties(WordProperties::impure().with_tag("untrusted:input")),
    ));
    interp.register_host_module(fs_mod, "fs").unwrap();

    let script = r#"
# requires: fs
: LOAD-ALL ( fs.READ ) ;
LOAD-ALL
"#;

    EXECUTED.store(false, Ordering::SeqCst);
    let program = interp.compile(script).unwrap();

    // Compile-only guarantee: zero words executed during compile()
    assert!(
        !EXECUTED.load(Ordering::SeqCst),
        "compile() must never execute words"
    );
    assert_eq!(program.requires, vec!["fs"]);

    // Capabilities & tags inside the nested `( fs.READ )` block propagate up to the program
    assert!(program
        .capabilities()
        .contains(&Capability::FsRead(PathBuf::from("issues/"))));
    assert!(program.properties().tags.contains("untrusted:input"));

    // Executing the compiled program pushes the CompiledBlock (still without running fs.READ)
    interp.execute_compiled(&program).unwrap();
    let block = match interp.stack_pop().unwrap() {
        ForthicValue::Block(b) => b,
        other => panic!("expected CompiledBlock, got {other:?}"),
    };
    assert!(!EXECUTED.load(Ordering::SeqCst));

    // Executing the block runs fs.READ
    interp.execute_block(&block).unwrap();
    assert!(EXECUTED.load(Ordering::SeqCst));
    assert_eq!(
        interp.stack_pop().unwrap(),
        ForthicValue::String("data".to_string())
    );
}

#[test]
fn static_block_captures_lexical_vars_and_isolates_child_frame() {
    let mut interp = Interpreter::standard("UTC");

    // Bind `.factor = 10` in outer lexical frame, then capture it in a block
    interp.store_var("factor".to_string(), ForthicValue::Int(10));
    let program = interp
        .compile(r#"( .factor LOAD * 99 .inner STORE )"#)
        .unwrap();
    interp.execute_compiled(&program).unwrap();

    let block = match interp.stack_pop().unwrap() {
        ForthicValue::Block(b) => b,
        other => panic!("expected Block, got {other:?}"),
    };

    // Mutating `.factor` in outer scope AFTER block capture does not alter captured snapshot
    interp.store_var("factor".to_string(), ForthicValue::Int(999));

    interp.stack_push(ForthicValue::Int(3));
    interp.execute_block(&block).unwrap();

    // 3 * 10 = 30 (used captured 10, not 999)
    assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Int(30));

    // Child-frame isolation: `.inner` stored inside block must not leak to outer frame
    assert_eq!(interp.load_var("inner"), None);
    assert_eq!(interp.load_var("factor"), Some(ForthicValue::Int(999)));
}

#[test]
fn nested_blocks_compile_and_execute_cleanly() {
    let mut interp = Interpreter::standard("UTC");
    let program = interp.compile("( ( 2 3 + ) )").unwrap();
    interp.execute_compiled(&program).unwrap();

    let outer = match interp.stack_pop().unwrap() {
        ForthicValue::Block(b) => b,
        other => panic!("expected outer Block, got {other:?}"),
    };
    interp.execute_block(&outer).unwrap();

    let inner = match interp.stack_pop().unwrap() {
        ForthicValue::Block(b) => b,
        other => panic!("expected inner Block, got {other:?}"),
    };
    interp.execute_block(&inner).unwrap();
    assert_eq!(interp.stack_pop().unwrap(), ForthicValue::Int(5));
}

#[test]
fn unterminated_or_unmatched_block_delimiters_error() {
    let interp = Interpreter::standard("UTC");
    assert!(interp.compile("( 1 2 +").is_err());
    assert!(interp.compile("1 2 + )").is_err());
    assert!(interp.compile(": BAD ( 1 2 ;").is_err());
}

#[test]
fn host_module_requires_mandatory_non_empty_prefix() {
    let mut interp = Interpreter::standard("UTC");
    let mut m = Module::new("fs".to_string());
    m.add_exportable_word(Arc::new(ModuleWord::new("READ".to_string(), |_| Ok(()))));

    // Empty prefix is rejected
    assert!(interp.register_host_module(m.clone(), "").is_err());
    assert!(interp.register_host_module(m.clone(), "   ").is_err());

    // Prefixed registration succeeds and exposes only `fs.READ`
    interp.register_host_module(m, "fs").unwrap();
    assert!(interp.compile("fs.READ").is_ok());
    assert!(interp.compile("READ").is_err());
}

#[test]
fn store_and_load_with_reversed_arg_hints_and_print_capability() {
    let mut interp = Interpreter::standard("UTC");
    interp
        .run(r#""active" .status STORE .status LOAD"#)
        .unwrap();
    assert_eq!(
        interp.stack_pop().unwrap(),
        ForthicValue::String("active".to_string())
    );

    // Reversed arguments: `.status "active" STORE` gives a guiding hint (#67)
    let err = interp.run(r#".status "active" STORE"#).unwrap_err();
    assert!(
        err.to_string()
            .contains("STORE takes value first, then .name"),
        "got: {err}"
    );

    // Whitespace in variable name gives a guiding hint (#67)
    let err2 = interp.run(r#".x "hello world" STORE"#).unwrap_err();
    assert!(
        err2.to_string().contains("whitespace") && err2.to_string().contains(".x STORE"),
        "got: {err2}"
    );

    // PRINT declares Capability::Stdout
    let prog = interp.compile(r#""hi" PRINT"#).unwrap();
    assert!(prog.capabilities().contains(&Capability::Stdout));
}

#[test]
fn compile_time_legacy_word_hints_guide_v1_migration() {
    let interp = Interpreter::standard("UTC");

    let cases = [
        ("VARIABLES", "STORE"),
        ("!", "STORE"),
        ("@", "LOAD"),
        ("USE-MODULES", "# requires:"),
        ("IF-RUN", "IF"),
        ("RUN", "( ... )"),
    ];
    for (legacy, expected_hint) in cases {
        let err = interp.compile(legacy).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("v1.0 hint:") && msg.contains(expected_hint),
            "legacy word '{legacy}' should hint '{expected_hint}', got: {msg}"
        );
    }
}
