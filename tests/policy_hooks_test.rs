//! Milestone 1.1 tests: Day-1 `Word` trait metadata, functorial capability/tag
//! union on `DefinitionWord`, `PolicyHook`, `ExecLimits`, and `TraceSink`.

use forthic::errors::ForthicError;
use forthic::interpreter::Interpreter;
use forthic::literals::ForthicValue;
use forthic::module::{InterpreterContext, Module, ModuleWord, Word};
use forthic::policy::{
    Capability, CapabilitySet, ExecContext, ExecLimits, LiftingMeta, PolicyDecision, PolicyHook,
    StackEffect, StackType, VecTraceSink, WordMetadata, WordProperties,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn noop_handler(_ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
    Ok(())
}

fn push_ok_handler(ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
    ctx.stack_push(ForthicValue::String("ok".to_string()));
    Ok(())
}

fn build_host_interpreter() -> Interpreter {
    let mut interp = Interpreter::standard("UTC");

    let mut fs_mod = Module::new("fs".to_string());
    let read_word = ModuleWord::with_doc(
        "READ".to_string(),
        push_ok_handler,
        "( path:string -- content:string )",
        "Read file contents",
    )
    .with_metadata(WordMetadata {
        signature: StackEffect::new(vec![StackType::Str], vec![StackType::Str]),
        capabilities: CapabilitySet::singleton(Capability::FsRead(PathBuf::from("issues/"))),
        properties: WordProperties::impure()
            .with_idempotent(true)
            .with_tag("untrusted:input"),
        lifting: LiftingMeta::new("Read file contents")
            .with_examples(["\"issues/001.md\" fs.READ"]),
    });
    fs_mod.add_exportable_word(Arc::new(read_word));

    let mut llm_mod = Module::new("llm".to_string());
    let ask_word = ModuleWord::with_doc(
        "ASK".to_string(),
        noop_handler,
        "( data:any prompt:string -- summary:string )",
        "Pure zero-I/O LLM completion",
    )
    .with_metadata(WordMetadata {
        signature: StackEffect::new(vec![StackType::Any, StackType::Str], vec![StackType::Str]),
        capabilities: CapabilitySet::singleton(Capability::LlmAsk),
        properties: WordProperties::impure()
            .with_lossy(true, Some("raw input summarized"))
            .with_tag("pure:no-tools"),
        lifting: LiftingMeta::new("Pure zero-I/O LLM completion"),
    });
    llm_mod.add_exportable_word(Arc::new(ask_word));

    interp.import_module(fs_mod, "fs");
    interp.import_module(llm_mod, "llm");
    interp
}

#[test]
fn definition_word_computes_functorial_capability_and_tag_union() {
    let mut interp = build_host_interpreter();

    // Compile a user definition composing fs.READ and llm.ASK
    interp.run(": TRIAGE fs.READ llm.ASK ;").unwrap();

    let triage = interp
        .cur_module()
        .find_word("TRIAGE")
        .expect("TRIAGE should be defined in current module");

    // V(f g) = V(f) ∪ V(g)
    let expected_caps: CapabilitySet = [
        Capability::FsRead(PathBuf::from("issues/")),
        Capability::LlmAsk,
    ]
    .into_iter()
    .collect();
    assert_eq!(triage.capabilities(), expected_caps);

    // Subset check against policy
    let mut policy_caps = expected_caps.clone();
    policy_caps.insert(Capability::FsWrite(PathBuf::from("reports/")));
    assert!(triage.capabilities().is_subset(&policy_caps));
    assert!(!policy_caps.is_subset(&triage.capabilities()));

    // Properties & tag union
    let props = triage.properties();
    assert!(!props.pure);
    assert!(props.lossy);
    assert_eq!(props.dropped_state.as_deref(), Some("raw input summarized"));
    assert!(props.tags.contains("untrusted:input"));
    assert!(props.tags.contains("pure:no-tools"));
    assert_eq!(props.tags.len(), 2);

    // Deterministic JSON serialization of CapabilitySet
    let json = serde_json::to_string(&triage.capabilities()).unwrap();
    let round_trip: CapabilitySet = serde_json::from_str(&json).unwrap();
    assert_eq!(round_trip, expected_caps);
}

#[test]
fn policy_hook_deny_and_require_approval_block_before_word_runs() {
    static SIDE_EFFECT_RAN: AtomicBool = AtomicBool::new(false);

    fn dangerous_handler(_ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        SIDE_EFFECT_RAN.store(true, Ordering::SeqCst);
        Ok(())
    }

    struct BlockTagPolicy {
        require_approval: bool,
    }

    impl PolicyHook for BlockTagPolicy {
        fn before_word(&self, word: &dyn Word, _ctx: &ExecContext) -> PolicyDecision {
            if word.properties().tags.contains("approval:required") {
                if self.require_approval {
                    PolicyDecision::RequireApproval("human sign-off needed".to_string())
                } else {
                    PolicyDecision::Deny("destructive action forbidden".to_string())
                }
            } else {
                PolicyDecision::Allow
            }
        }
    }

    let mut interp = Interpreter::standard("UTC");
    let mut ops_mod = Module::new("ops".to_string());
    let nuke = ModuleWord::new("DEPLOY".to_string(), dangerous_handler)
        .with_capabilities(CapabilitySet::singleton(Capability::ProcessExec(
            "deploy".to_string(),
        )))
        .with_properties(WordProperties::impure().with_tag("approval:required"));
    ops_mod.add_exportable_word(Arc::new(nuke));
    interp.import_module(ops_mod, "ops");

    // 1. Deny blocks top-level execution before handler runs
    SIDE_EFFECT_RAN.store(false, Ordering::SeqCst);
    interp.set_policy_hook(Some(Arc::new(BlockTagPolicy {
        require_approval: false,
    })));
    let err = interp.run("ops.DEPLOY").unwrap_err();
    assert!(
        matches!(err, ForthicError::PolicyDenied { ref word, .. } if word == "ops.DEPLOY"),
        "expected PolicyDenied, got: {err:?}"
    );
    assert!(
        !SIDE_EFFECT_RAN.load(Ordering::SeqCst),
        "handler must not run when PolicyHook returns Deny"
    );

    // 2. RequireApproval also blocks inside a user definition without wrapping
    interp.set_policy_hook(Some(Arc::new(BlockTagPolicy {
        require_approval: true,
    })));
    interp.run(": SHIP ops.DEPLOY ;").unwrap();
    let err = interp.run("SHIP").unwrap_err();
    assert!(
        matches!(err, ForthicError::ApprovalRequired { ref word, .. } if word == "SHIP" || word == "ops.DEPLOY"),
        "expected ApprovalRequired, got: {err:?}"
    );
    assert!(
        !SIDE_EFFECT_RAN.load(Ordering::SeqCst),
        "handler must not run when PolicyHook returns RequireApproval"
    );
}

#[test]
fn exec_limits_halt_runaway_execution_and_llm_budget() {
    let mut interp = build_host_interpreter();

    // 1. Step limit halts cleanly mid-pipeline
    interp.set_exec_context(ExecContext::new().with_limits(ExecLimits {
        max_steps: Some(3),
        deadline: None,
        max_llm_calls: None,
    }));
    let err = interp.run("1 2 + 3 + 4 +").unwrap_err();
    assert!(
        matches!(err, ForthicError::ExecutionLimitExceeded { .. }),
        "expected ExecutionLimitExceeded, got: {err:?}"
    );
    assert_eq!(interp.exec_context().steps(), 3);

    // 2. LLM call budget halts on second llm.ASK
    interp.reset();
    interp.set_exec_context(ExecContext::new().with_limits(ExecLimits {
        max_steps: None,
        deadline: None,
        max_llm_calls: Some(1),
    }));
    let err = interp.run("llm.ASK llm.ASK").unwrap_err();
    assert!(
        matches!(err, ForthicError::ExecutionLimitExceeded { .. }),
        "expected ExecutionLimitExceeded on 2nd llm.ASK, got: {err:?}"
    );
    assert_eq!(interp.exec_context().llm_calls(), 1);
}

#[test]
fn trace_sink_records_events_with_metadata_and_dry_run_flag() {
    let mut interp = build_host_interpreter();
    let sink = Arc::new(VecTraceSink::new());

    interp.set_exec_context(ExecContext::new().with_dry_run(true));
    interp.set_trace_sink(Some(sink.clone()));

    interp.run("fs.READ llm.ASK").unwrap();

    let events = sink.events();
    assert_eq!(events.len(), 2);

    assert_eq!(events[0].step, 1);
    assert_eq!(events[0].word, "fs.READ");
    assert!(events[0].dry_run);
    assert!(events[0]
        .capabilities
        .contains(&Capability::FsRead(PathBuf::from("issues/"))));
    assert!(events[0].tags.contains("untrusted:input"));

    assert_eq!(events[1].step, 2);
    assert_eq!(events[1].word, "llm.ASK");
    assert!(events[1].dry_run);
    assert!(events[1].capabilities.contains(&Capability::LlmAsk));
    assert_eq!(
        events[1].dropped_state.as_deref(),
        Some("raw input summarized")
    );
}
