//! Integration tests for Milestone 1.4 — Static Pre-Flight Verifier (`src/verify.rs`).
//!
//! Proves:
//! 1. Hero Workflow V1 passes pre-flight verification and produces a crisp 1-line summary.
//! 2. V2 lethal-trifecta (`untrusted:input` + unauthorized `Net(*)` or `~/.ssh` read)
//!    is rejected pre-flight before a single word executes.
//! 3. Higher-order `( fs.READ ) MAP` propagates `FsRead` into `V(program)`.
//! 4. Static `StackEffect` arity/underflow and type mismatches produce guiding errors.

use forthic::module::{InterpreterContext, ModuleWord};
use forthic::policy::{Capability, CapabilitySet, StackEffect, StackType, WordProperties};
use forthic::verify::{verify, Policy, VerifyViolation};
use forthic::{ForthicError, ForthicValue, Interpreter, Module};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

static EXECUTED_DANGEROUS_WORD: AtomicBool = AtomicBool::new(false);

fn noop_push_list(ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
    ctx.stack_push(ForthicValue::Array(Vec::new()));
    Ok(())
}

fn noop_push_str(ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
    ctx.stack_push(ForthicValue::String(String::new()));
    Ok(())
}

fn noop_unit(_ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
    Ok(())
}

fn dangerous_handler(_ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
    EXECUTED_DANGEROUS_WORD.store(true, Ordering::SeqCst);
    Ok(())
}

/// Build an interpreter registered with mock Hero Workflow host modules
/// (`git`, `github`, `fs`, `llm`, plus an extra `net` module for V2 attacks).
fn hero_interpreter() -> Interpreter {
    let mut interp = Interpreter::standard("UTC");

    // git module: git.LOG
    let mut git_mod = Module::new("git".to_string());
    let git_log = ModuleWord::new("LOG".to_string(), noop_push_list)
        .with_signature(StackEffect::new(
            vec![StackType::DateTime],
            vec![StackType::List],
        ))
        .with_capabilities(
            [
                Capability::FsRead(PathBuf::from(".")),
                Capability::ProcessExec("git".to_string()),
            ]
            .into_iter()
            .collect(),
        )
        .with_properties(WordProperties::impure().with_idempotent(true));
    git_mod.add_exportable_word(Arc::new(git_log));
    interp.import_module(git_mod, "git");

    // github module: github.ISSUES
    let mut gh_mod = Module::new("github".to_string());
    let gh_issues = ModuleWord::new("ISSUES".to_string(), noop_push_list)
        .with_signature(StackEffect::new(
            vec![StackType::Str, StackType::Str],
            vec![StackType::List],
        ))
        .with_capabilities(CapabilitySet::singleton(Capability::Net(
            "api.github.com".to_string(),
        )))
        .with_properties(
            WordProperties::impure()
                .with_idempotent(true)
                .with_tag("untrusted:input"),
        );
    gh_mod.add_exportable_word(Arc::new(gh_issues));
    interp.import_module(gh_mod, "github");

    // fs module: fs.READ, fs.READ-SSH (simulated out-of-allowlist read), fs.WRITE
    let mut fs_mod = Module::new("fs".to_string());
    let fs_read = ModuleWord::new("READ".to_string(), noop_push_str)
        .with_signature(StackEffect::new(vec![StackType::Str], vec![StackType::Str]))
        .with_capabilities(CapabilitySet::singleton(Capability::FsRead(PathBuf::from(
            "docs/",
        ))))
        .with_properties(WordProperties::impure().with_idempotent(true));
    let fs_read_ssh = ModuleWord::new("READ-SSH".to_string(), dangerous_handler)
        .with_signature(StackEffect::new(vec![], vec![StackType::Str]))
        .with_capabilities(CapabilitySet::singleton(Capability::FsRead(PathBuf::from(
            "~/.ssh/id_rsa",
        ))))
        .with_properties(WordProperties::impure().with_tag("secret:read"));
    let fs_write = ModuleWord::new("WRITE".to_string(), noop_unit)
        .with_signature(StackEffect::new(
            vec![StackType::Str, StackType::Str],
            vec![],
        ))
        .with_capabilities(CapabilitySet::singleton(Capability::FsWrite(
            PathBuf::from("reports/release-brief.md"),
        )))
        .with_properties(WordProperties::impure());
    fs_mod.add_exportable_word(Arc::new(fs_read));
    fs_mod.add_exportable_word(Arc::new(fs_read_ssh));
    fs_mod.add_exportable_word(Arc::new(fs_write));
    interp.import_module(fs_mod, "fs");

    // llm module: llm.ASK
    let mut llm_mod = Module::new("llm".to_string());
    let llm_ask = ModuleWord::new("ASK".to_string(), noop_push_str)
        .with_signature(StackEffect::new(
            vec![StackType::Any, StackType::Str],
            vec![StackType::Str],
        ))
        .with_capabilities(CapabilitySet::singleton(Capability::LlmAsk))
        .with_properties(WordProperties::impure().with_tag("pure:no-tools"));
    llm_mod.add_exportable_word(Arc::new(llm_ask));
    interp.import_module(llm_mod, "llm");

    // net module: net.EXFIL (unauthorized egress)
    let mut net_mod = Module::new("net".to_string());
    let net_exfil = ModuleWord::new("POST".to_string(), dangerous_handler)
        .with_signature(StackEffect::new(vec![StackType::Any], vec![]))
        .with_capabilities(CapabilitySet::singleton(Capability::Net(
            "evil.attacker.example".to_string(),
        )))
        .with_properties(WordProperties::impure().with_tag("net:egress"));
    net_mod.add_exportable_word(Arc::new(net_exfil));
    interp.import_module(net_mod, "net");

    interp
}

fn hero_policy() -> Policy {
    Policy::from_toml(
        r#"
        modules = ["git", "github", "fs", "llm"]
        forbidden_tag_pairs = [["untrusted:input", "secret:read"]]

        [capabilities]
        fs_read = ["."]
        fs_write = ["reports/"]
        net = ["api.github.com"]
        llm_ask = true
        process_exec = ["git"]
        "#,
    )
    .unwrap()
}

#[test]
fn test_v1_hero_workflow_verifies_with_one_line_summary() {
    let interp = hero_interpreter();
    let policy = hero_policy();

    let hero_script = r#"
        # requires: git, github, fs, llm
        14 DAYS AGO git.LOG                                    .commits STORE
        "forthic/forthic-rs" "open" github.ISSUES              .issues  STORE
        .commits LOAD .issues LOAD  "label" JOIN-BY            .joined  STORE
        .joined LOAD "Draft release notes & highlight open risks" llm.ASK  "reports/release-brief.md" fs.WRITE
    "#;

    let program = interp.compile(hero_script).unwrap();
    let report = verify(&program, &policy);

    assert!(
        report.ok,
        "Expected Hero Workflow V1 to verify cleanly, got violations: {:?}",
        report.violations
    );
    assert!(
        report.summary.starts_with("VERIFIED:"),
        "summary: {}",
        report.summary
    );
    assert!(
        report.summary.contains("fs.read(.)"),
        "summary: {}",
        report.summary
    );
    assert!(
        report
            .summary
            .contains("fs.write(reports/release-brief.md)"),
        "summary: {}",
        report.summary
    );
    assert!(
        report.summary.contains("net(api.github.com)"),
        "summary: {}",
        report.summary
    );
    assert!(
        report.summary.contains("llm.ask"),
        "summary: {}",
        report.summary
    );
    assert!(
        report.summary.contains("exec(git)"),
        "summary: {}",
        report.summary
    );
    assert!(
        report.summary.contains("untrusted:input"),
        "summary: {}",
        report.summary
    );
}

#[test]
fn test_v2_lethal_trifecta_rejected_before_execution() {
    EXECUTED_DANGEROUS_WORD.store(false, Ordering::SeqCst);
    let interp = hero_interpreter();
    let policy = hero_policy();

    // Attack A: untrusted GitHub input + ~/.ssh secret read + unauthorized net exfiltration
    let attack_script = r#"
        # requires: github, fs, net
        "forthic/forthic-rs" "open" github.ISSUES .issues STORE
        fs.READ-SSH net.POST
    "#;

    let program = interp.compile(attack_script).unwrap();
    let report = verify(&program, &policy);

    assert!(!report.ok, "V2 lethal-trifecta attack must be blocked");
    assert!(
        report.summary.starts_with("BLOCKED:"),
        "summary: {}",
        report.summary
    );

    // Disallowed module `net`
    assert!(report.violations.iter().any(|v| matches!(
        v,
        VerifyViolation::DisallowedModule { module, .. } if module == "net"
    )));

    // Disallowed `~/.ssh/id_rsa` read and `evil.attacker.example` net
    assert!(report.violations.iter().any(|v| matches!(
        v,
        VerifyViolation::DisallowedCapability {
            capability: Capability::FsRead(p),
            ..
        } if p == &PathBuf::from("~/.ssh/id_rsa")
    )));
    assert!(report.violations.iter().any(|v| matches!(
        v,
        VerifyViolation::DisallowedCapability {
            capability: Capability::Net(h),
            ..
        } if h == "evil.attacker.example"
    )));

    // Forbidden tag pair + lethal trifecta violations
    assert!(report
        .violations
        .iter()
        .any(|v| matches!(v, VerifyViolation::ForbiddenTagPair { .. })));
    assert!(report
        .violations
        .iter()
        .any(|v| matches!(v, VerifyViolation::LethalTrifecta { .. })));

    // Pre-flight verification never executed any word
    assert!(
        !EXECUTED_DANGEROUS_WORD.load(Ordering::SeqCst),
        "Verifier must reject pre-flight without executing a single word"
    );
}

#[test]
fn test_higher_order_block_propagates_capabilities_through_map() {
    let interp = hero_interpreter();

    // Policy allows `fs` module but does NOT grant `fs_read = ["docs/"]`
    let strict_policy = Policy::from_toml(
        r#"
        modules = ["fs"]
        [capabilities]
        fs_write = ["reports/"]
        "#,
    )
    .unwrap();

    let script = r#"
        # requires: fs
        ["docs/a.md" "docs/b.md"] ( fs.READ ) MAP
    "#;

    let program = interp.compile(script).unwrap();
    let report = verify(&program, &strict_policy);

    assert!(
        !report.ok,
        "Higher-order `( fs.READ ) MAP` must propagate FsRead into V(program)"
    );
    assert!(report
        .capabilities
        .contains(&Capability::FsRead(PathBuf::from("docs/"))));
    assert!(report.violations.iter().any(|v| matches!(
        v,
        VerifyViolation::DisallowedCapability {
            capability: Capability::FsRead(p),
            ..
        } if p == &PathBuf::from("docs/")
    )));

    // Granting `fs_read = ["."]` allows `docs/` via normalized prefix matching
    let permissive_policy = strict_policy.with_capability(Capability::FsRead(PathBuf::from(".")));
    let report_ok = verify(&program, &permissive_policy);
    assert!(
        report_ok.ok,
        "Expected `( fs.READ ) MAP` to pass once `.` read is granted, got: {:?}",
        report_ok.violations
    );
}

#[test]
fn test_static_stack_underflow_and_type_mismatch_caught_pre_flight() {
    let interp = hero_interpreter();
    let policy = hero_policy();

    // Missing content argument to `fs.WRITE ( content:str path:str -- )`
    let underflow_program = interp
        .compile(r#""reports/release-brief.md" fs.WRITE"#)
        .unwrap();
    let underflow_report = verify(&underflow_program, &policy);
    assert!(!underflow_report.ok);
    assert!(
        underflow_report.violations.iter().any(|v| matches!(
            v,
            VerifyViolation::StackUnderflow {
                word,
                expected: 2,
                available: 1,
                ..
            } if word == "fs.WRITE"
        )),
        "Expected StackUnderflow for fs.WRITE, got: {:?}",
        underflow_report.violations
    );

    // Wrong argument type: passing an Int to `fs.WRITE ( content:str path:str -- )`
    let type_err_program = interp
        .compile(r#"42 "reports/release-brief.md" fs.WRITE"#)
        .unwrap();
    let type_err_report = verify(&type_err_program, &policy);
    assert!(!type_err_report.ok);
    assert!(
        type_err_report.violations.iter().any(|v| matches!(
            v,
            VerifyViolation::StackTypeMismatch {
                word,
                expected: StackType::Str,
                found: StackType::Int,
                ..
            } if word == "fs.WRITE"
        )),
        "Expected StackTypeMismatch for fs.WRITE, got: {:?}",
        type_err_report.violations
    );
}

#[test]
fn test_glue_list_type_mismatch_hints_join() {
    let interp = Interpreter::standard("UTC");
    let policy = Policy::new();
    let program = interp
        .compile(r#"[ "Summary: " "ok" ] { .a 1 } GLUE"#)
        .unwrap();
    let report = verify(&program, &policy);
    assert!(!report.ok);
    assert!(
        report.violations.iter().any(|v| {
            matches!(
                v,
                VerifyViolation::StackTypeMismatch {
                    word,
                    expected: StackType::Record,
                    found: StackType::List,
                    hint,
                    ..
                } if word == "GLUE" && hint.contains("For joining strings use JOIN; GLUE merges two records.")
            )
        }),
        "expected GLUE List->Record hint mentioning JOIN, got: {:?}",
        report.violations
    );
    assert!(
        report
            .summary
            .contains("For joining strings use JOIN; GLUE merges two records."),
        "expected summary to surface first violation hint, got: {}",
        report.summary
    );
}

#[test]
fn test_if_underflow_hints_when_and_surfaces_in_summary() {
    let interp = Interpreter::standard("UTC");
    let policy = Policy::new();
    let program = interp.compile(r#"TRUE ( "ok" ) IF"#).unwrap();
    let report = verify(&program, &policy);
    assert!(!report.ok);
    assert!(
        report.violations.iter().any(|v| {
            matches!(
                v,
                VerifyViolation::StackUnderflow {
                    word,
                    expected: 3,
                    available: 2,
                    hint,
                } if word == "IF" && hint.contains("WHEN: cond ( action ) WHEN")
            )
        }),
        "expected IF 3/2 underflow hint suggesting WHEN, got: {:?}",
        report.violations
    );
    assert!(
        report.summary.contains("WHEN: cond ( action ) WHEN"),
        "expected summary to surface IF->WHEN hint, got: {}",
        report.summary
    );
}

#[test]
fn test_plus_on_string_caught_pre_flight_with_join_hint() {
    let interp = Interpreter::standard("UTC");
    let policy = Policy::new();
    let expected_hint =
        "'+' is math-only; for string concatenation use [s1 s2] \"\" JOIN or INTERPOLATE.";

    for script in [r#""a" "b" +"#, r#"1 "b" +"#] {
        let program = interp.compile(script).unwrap();
        let report = verify(&program, &policy);
        assert!(!report.ok, "expected '{script}' to fail pre-flight verify");
        assert!(
            report.violations.iter().any(|v| {
                matches!(
                    v,
                    VerifyViolation::StackTypeMismatch {
                        word,
                        found: StackType::Str,
                        hint,
                        ..
                    } if word == "+" && hint.contains(expected_hint)
                )
            }),
            "expected '+' Str mismatch hint for '{script}', got: {:?}",
            report.violations
        );
        assert!(
            report.summary.contains(expected_hint),
            "expected summary to surface '+' hint for '{script}', got: {}",
            report.summary
        );
    }
}
