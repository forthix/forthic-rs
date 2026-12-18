//! Milestone 1.2 (Micro-Commit 3) tests: `execute_compiled` and `execute_block`
//! route every word through `Interpreter::dispatch_word`, enforcing `ExecLimits`,
//! `PolicyHook`, and `TraceSink` uniformly.

use forthic::errors::ForthicError;
use forthic::interpreter::Interpreter;
use forthic::literals::ForthicValue;
use forthic::module::{Module, ModuleWord, Word};
use forthic::policy::{
    Capability, CapabilitySet, ExecContext, ExecLimits, PolicyDecision, PolicyHook, VecTraceSink,
    WordProperties,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[test]
fn hooks_enforced_inside_compiled_program_and_executed_blocks() {
    static RAN_BLOCKED: AtomicBool = AtomicBool::new(false);

    struct DenyWritePolicy;
    impl PolicyHook for DenyWritePolicy {
        fn before_word(&self, word: &dyn Word, _ctx: &ExecContext) -> PolicyDecision {
            if word
                .capabilities()
                .iter()
                .any(|c| matches!(c, Capability::FsWrite(_)))
            {
                PolicyDecision::Deny("writes blocked in block execution".to_string())
            } else {
                PolicyDecision::Allow
            }
        }
    }

    let mut interp = Interpreter::standard("UTC");
    let mut fs_mod = Module::new("fs".to_string());
    fs_mod.add_exportable_word(Arc::new(
        ModuleWord::new("WRITE".to_string(), |_| {
            RAN_BLOCKED.store(true, Ordering::SeqCst);
            Ok(())
        })
        .with_capabilities(CapabilitySet::singleton(Capability::FsWrite(
            PathBuf::from("reports/out.md"),
        )))
        .with_properties(WordProperties::impure().with_tag("fs:mutation")),
    ));
    interp.register_host_module(fs_mod, "fs").unwrap();

    // Compile a block containing fs.WRITE
    let program = interp.compile("( 1 2 + fs.WRITE )").unwrap();
    let sink = Arc::new(VecTraceSink::new());
    interp.set_trace_sink(Some(sink.clone()));

    // Executing top-level pushes the block without running fs.WRITE
    interp.execute_compiled(&program).unwrap();
    let block = match interp.stack_pop().unwrap() {
        ForthicValue::Block(b) => b,
        other => panic!("expected Block, got {other:?}"),
    };

    // Attach PolicyHook before executing the block: traces `1`, `2`, `+`, then blocks `fs.WRITE`
    interp.set_policy_hook(Some(Arc::new(DenyWritePolicy)));
    RAN_BLOCKED.store(false, Ordering::SeqCst);
    let err = interp.execute_block(&block).unwrap_err();
    assert!(
        matches!(err, ForthicError::PolicyDenied { ref word, .. } if word == "fs.WRITE"),
        "expected PolicyDenied on fs.WRITE inside block, got: {err:?}"
    );
    assert!(!RAN_BLOCKED.load(Ordering::SeqCst));

    // TraceSink recorded `<block>` push + `1`, `2`, `+` inside the block
    let words: Vec<String> = sink.events().into_iter().map(|e| e.word).collect();
    assert_eq!(words, vec!["<block>", "1", "2", "+"]);
}

#[test]
fn exec_limits_enforced_inside_executed_block() {
    let mut interp = Interpreter::standard("UTC");
    let program = interp.compile("( 1 2 + 3 + 4 + )").unwrap();

    interp.execute_compiled(&program).unwrap();
    let block = match interp.stack_pop().unwrap() {
        ForthicValue::Block(b) => b,
        other => panic!("expected Block, got {other:?}"),
    };

    interp.set_exec_context(ExecContext::new().with_limits(ExecLimits {
        max_steps: Some(3),
        deadline: None,
        max_llm_calls: None,
    }));
    let err = interp.execute_block(&block).unwrap_err();
    assert!(
        matches!(err, ForthicError::ExecutionLimitExceeded { .. }),
        "expected ExecutionLimitExceeded inside block, got: {err:?}"
    );
    assert_eq!(interp.exec_context().steps(), 3);
}
