//! End-to-end Hero Workflow integration test for Milestone 2.2.
//!
//! Runs the exact 4-line Hero Workflow through the real `git`, `github`, `fs`,
//! and `llm` host modules:
//!   `compile` -> `verify(&program, &policy)` -> `execute_compiled`
//! covering:
//! 1. Normal execution (produces `reports/release-brief.md` with joined commits + issues)
//! 2. `dry_run` preview mode (skips disk write & records planned LLM + write in `TraceEvent`)
//! 3. `ExecLimits.max_llm_calls` enforcement on `llm.ASK`
//! 4. V2 lethal-trifecta pre-flight rejection with real `github.ISSUES` (`untrusted:input`)
#![allow(clippy::result_large_err)]

use forthic::module::{InterpreterContext, ModuleWord};
use forthic::modules::host::{
    fs_module, git_module, github_module, llm_module, FsHostConfig, GitHostConfig,
    GithubHostConfig, LlmHostConfig,
};
use forthic::policy::{
    Capability, CapabilitySet, ExecContext, ExecLimits, StackEffect, StackType, VecTraceSink,
    WordProperties,
};
use forthic::verify::{verify, Policy, VerifyViolation};
use forthic::{ForthicError, Interpreter, Module};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const HERO_SCRIPT: &str = r#"
# requires: git, github, fs, llm
14 DAYS AGO git.LOG                                    .commits STORE
"forthic/forthic-rs" "open" github.ISSUES              .issues  STORE
.commits LOAD .issues LOAD  "label" JOIN-BY            .joined  STORE
.joined LOAD "Draft release notes & highlight open risks" llm.ASK  "reports/release-brief.md" fs.WRITE
"#;

fn setup_hero_workspace(prefix: &str) -> (PathBuf, PathBuf) {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let repo = std::env::temp_dir().join(format!("{prefix}-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&repo).unwrap();

    let run_git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Ada Lovelace")
            .env("GIT_AUTHOR_EMAIL", "ada@example.com")
            .env("GIT_COMMITTER_NAME", "Ada Lovelace")
            .env("GIT_COMMITTER_EMAIL", "ada@example.com")
            .status()
            .expect("run git");
        assert!(status.success(), "git {:?} failed", args);
    };

    run_git(&["init", "-q"]);
    fs::write(repo.join("verify.rs"), "// static verifier").unwrap();
    run_git(&["add", "verify.rs"]);
    run_git(&["commit", "-q", "-m", "feat(verify): add static verifier"]);

    fs::write(repo.join("sandbox.rs"), "// landlock bridge").unwrap();
    run_git(&["add", "sandbox.rs"]);
    run_git(&["commit", "-q", "-m", "feat(sandbox): add Landlock bridge"]);

    let fixture = repo.join("github-issues-fixture.json");
    fs::write(
        &fixture,
        r#"[
            {
                "number": 101,
                "title": "Add pre-flight lethal-trifecta guard",
                "state": "open",
                "user": { "login": "alice" },
                "labels": [{ "name": "verify" }],
                "body": "Ensure untrusted:input cannot combine with unauthorized reads.",
                "html_url": "https://github.com/forthic/forthic-rs/issues/101"
            },
            {
                "number": 102,
                "title": "Enforce Landlock ABI::V5 on Linux",
                "state": "open",
                "user": { "login": "bob" },
                "labels": [{ "name": "sandbox" }],
                "body": "Map verified CapabilitySet directly to Landlock rules.",
                "html_url": "https://github.com/forthic/forthic-rs/issues/102"
            },
            {
                "number": 103,
                "title": "Closed issue should be filtered out",
                "state": "closed",
                "user": { "login": "carol" },
                "labels": [{ "name": "verify" }],
                "body": "Already done."
            }
        ]"#,
    )
    .unwrap();

    (repo, fixture)
}

fn build_hero_interpreter(repo: &PathBuf, fixture: &PathBuf) -> Interpreter {
    let mut interp = Interpreter::standard("UTC");
    interp
        .register_host_module(git_module(GitHostConfig::new(repo)), "git")
        .unwrap();
    interp
        .register_host_module(
            github_module(GithubHostConfig::from_fixture(fixture)),
            "github",
        )
        .unwrap();
    interp
        .register_host_module(fs_module(FsHostConfig::new(repo)), "fs")
        .unwrap();
    interp
        .register_host_module(llm_module(LlmHostConfig::mock()), "llm")
        .unwrap();
    interp
}

fn build_hero_policy(repo: &Path) -> Policy {
    Policy::new()
        .with_modules(["git", "github", "fs", "llm"])
        .with_capabilities([
            Capability::FsRead(repo.to_path_buf()),
            Capability::FsWrite(repo.join("reports")),
            Capability::Net("api.github.com".to_string()),
            Capability::LlmAsk,
            Capability::ProcessExec("git".to_string()),
        ])
        .with_forbidden_tag_pair("untrusted:input", "secret:read")
}

#[test]
fn test_hero_workflow_normal_and_dry_run_end_to_end() {
    let (repo, fixture) = setup_hero_workspace("forthic-hero-e2e");
    let policy = build_hero_policy(&repo);

    // --- 1. dry_run preview (V4) ---
    let mut dry_interp = build_hero_interpreter(&repo, &fixture);
    let trace = Arc::new(VecTraceSink::new());
    dry_interp.set_trace_sink(Some(trace.clone()));
    dry_interp.set_exec_context(ExecContext::new().with_dry_run(true));

    let program = dry_interp.compile(HERO_SCRIPT).unwrap();
    let report = verify(&program, &policy);
    assert!(
        report.ok,
        "Hero Workflow must verify cleanly, got: {:?}",
        report.violations
    );
    assert!(
        report.summary.starts_with("VERIFIED:"),
        "{}",
        report.summary
    );
    assert!(report.tags.contains("untrusted:input"));
    assert!(report.tags.contains("pure:no-tools"));

    dry_interp.execute_compiled(&program).unwrap();

    let out_file = repo.join("reports/release-brief.md");
    assert!(
        !out_file.exists(),
        "dry_run must not write reports/release-brief.md to disk"
    );
    let events = trace.events();
    assert!(events.iter().any(|e| {
        e.word == "llm.ASK"
            && e.dry_run
            && e.detail
                .as_deref()
                .unwrap_or("")
                .contains("[dry-run] llm.ASK planned:")
    }));
    assert!(events.iter().any(|e| {
        e.word == "fs.WRITE"
            && e.dry_run
            && e.detail.as_deref().unwrap_or("").contains("planned write:")
    }));

    // --- 2. Normal execution (V1) ---
    let mut live_interp = build_hero_interpreter(&repo, &fixture);
    let live_prog = live_interp.compile(HERO_SCRIPT).unwrap();
    assert!(verify(&live_prog, &policy).ok);
    live_interp.execute_compiled(&live_prog).unwrap();

    let brief = fs::read_to_string(&out_file).expect("release-brief.md must exist");
    assert!(brief.contains("Draft release notes & highlight open risks"));
    assert!(
        brief.contains("verify"),
        "expected joined 'verify' group: {brief}"
    );
    assert!(
        brief.contains("sandbox"),
        "expected joined 'sandbox' group: {brief}"
    );
    assert!(
        !brief.contains("Closed issue should be filtered out"),
        "closed issue must be filtered by state=open"
    );

    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn test_llm_ask_enforces_max_llm_calls_budget() {
    let mut interp = Interpreter::standard("UTC");
    interp
        .register_host_module(llm_module(LlmHostConfig::mock()), "llm")
        .unwrap();
    interp.set_exec_context(ExecContext::new().with_limits(ExecLimits {
        max_steps: None,
        deadline: None,
        max_llm_calls: Some(1),
    }));

    let err = interp
        .run(r#" "a" "first prompt" llm.ASK "second prompt" llm.ASK "#)
        .unwrap_err();
    assert!(
        matches!(err, ForthicError::ExecutionLimitExceeded { .. }),
        "Expected ExecutionLimitExceeded on 2nd llm.ASK, got: {err:?}"
    );
}

fn noop_word(_ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
    Ok(())
}

#[test]
fn test_v2_lethal_trifecta_rejected_with_real_github_module() {
    let (repo, fixture) = setup_hero_workspace("forthic-hero-v2");
    let mut interp = build_hero_interpreter(&repo, &fixture);
    let policy = build_hero_policy(&repo);

    // Add a simulated unauthorized egress word
    let mut net_mod = Module::new("net".to_string());
    let exfil = ModuleWord::new("EXFIL".to_string(), noop_word)
        .with_signature(StackEffect::new(vec![StackType::Any], vec![]))
        .with_capabilities(CapabilitySet::singleton(Capability::Net(
            "attacker.invalid".to_string(),
        )))
        .with_properties(WordProperties::impure().with_tag("net:egress"));
    net_mod.add_exportable_word(Arc::new(exfil));
    interp.register_host_module(net_mod, "net").unwrap();

    let attack = r#"
        # requires: github, net
        "forthic/forthic-rs" "open" github.ISSUES net.EXFIL
    "#;
    let program = interp.compile(attack).unwrap();
    let report = verify(&program, &policy);

    assert!(
        !report.ok,
        "V2 attack with real github.ISSUES must be blocked"
    );
    assert!(report
        .violations
        .iter()
        .any(|v| matches!(v, VerifyViolation::LethalTrifecta { .. })));

    let _ = fs::remove_dir_all(&repo);
}
