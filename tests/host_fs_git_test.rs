//! Integration tests for Milestone 2.2 (1/2) — `fs` and `git` host modules.

use forthic::modules::host::{fs_module, git_module, FsHostConfig, GitHostConfig};
use forthic::policy::{Capability, ExecContext, VecTraceSink};
use forthic::{ForthicError, ForthicValue, Interpreter};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(prefix: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn test_fs_list_read_write_and_dry_run() {
    let root = temp_dir("forthic-host-fs");
    let docs_dir = root.join("docs");
    fs::create_dir_all(&docs_dir).unwrap();
    fs::write(docs_dir.join("b.txt"), "beta").unwrap();
    fs::write(docs_dir.join("a.txt"), "alpha").unwrap();

    let mut interp = Interpreter::standard("UTC");
    interp
        .register_host_module(fs_module(FsHostConfig::new(&root)), "fs")
        .unwrap();

    // 1. fs.LIST returns deterministically sorted paths
    interp.run(r#""docs" fs.LIST"#).unwrap();
    let listed = interp.stack_pop().unwrap();
    assert_eq!(
        listed,
        ForthicValue::Array(vec![
            ForthicValue::String("docs/a.txt".to_string()),
            ForthicValue::String("docs/b.txt".to_string()),
        ])
    );

    // 2. fs.READ reads allowlisted file
    interp.run(r#""docs/a.txt" fs.READ"#).unwrap();
    assert_eq!(
        interp.stack_pop().unwrap(),
        ForthicValue::String("alpha".to_string())
    );

    // 3. fs.WRITE in dry_run skips disk mutation and records planned write in TraceEvent.detail
    let trace = Arc::new(VecTraceSink::new());
    interp.set_trace_sink(Some(trace.clone()));
    interp.set_exec_context(ExecContext::new().with_dry_run(true));

    interp
        .run(r##""# Draft Brief" "reports/brief.md" fs.WRITE"##)
        .unwrap();

    let out_file = root.join("reports/brief.md");
    assert!(
        !out_file.exists(),
        "dry_run must NOT create or mutate reports/brief.md on disk"
    );

    let write_event = trace
        .events()
        .into_iter()
        .find(|e| e.word == "fs.WRITE")
        .expect("expected TraceEvent for fs.WRITE");
    assert!(write_event.dry_run);
    let detail = write_event
        .detail
        .expect("expected planned write detail in TraceEvent");
    assert!(detail.contains("planned write:"), "got detail: {detail}");
    assert!(detail.contains("reports/brief.md"), "got detail: {detail}");

    // 4. fs.WRITE in normal mode writes to disk
    interp.set_exec_context(ExecContext::new().with_dry_run(false));
    interp
        .run(r##""# Final Brief" "reports/brief.md" fs.WRITE"##)
        .unwrap();
    assert_eq!(fs::read_to_string(&out_file).unwrap(), "# Final Brief");

    // 5. Path-escape attempts outside allowlist fail with PolicyDenied
    let err = interp.run(r#""../outside.txt" fs.READ"#).unwrap_err();
    assert!(
        matches!(err, ForthicError::PolicyDenied { .. }),
        "expected PolicyDenied for traversal read, got: {err:?}"
    );
    let err_write = interp
        .run(r#""evil" "docs/tamper.txt" fs.WRITE"#)
        .unwrap_err();
    assert!(
        matches!(err_write, ForthicError::PolicyDenied { .. }),
        "expected PolicyDenied for write outside reports/, got: {err_write:?}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_git_log_against_temp_repo() {
    let repo = temp_dir("forthic-host-git");

    let run_git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Test Author")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test Author")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .expect("run git");
        assert!(status.success(), "git {:?} failed", args);
    };

    run_git(&["init", "-q"]);
    fs::write(repo.join("verify.rs"), "// verify").unwrap();
    run_git(&["add", "verify.rs"]);
    run_git(&["commit", "-q", "-m", "feat(verify): add static verifier"]);

    fs::write(repo.join("sandbox.rs"), "// sandbox").unwrap();
    run_git(&["add", "sandbox.rs"]);
    run_git(&["commit", "-q", "-m", "fix(sandbox): handle file fds"]);

    let mut interp = Interpreter::standard("UTC");
    interp
        .register_host_module(git_module(GitHostConfig::new(&repo)), "git")
        .unwrap();

    // Check 4-field metadata on git.LOG
    let prog = interp.compile("14 DAYS AGO git.LOG").unwrap();
    let caps = prog.capabilities();
    assert!(caps.contains(&Capability::FsRead(repo.clone())));
    assert!(caps.contains(&Capability::ProcessExec("git".to_string())));

    // Execute and inspect commit records
    interp.execute_compiled(&prog).unwrap();
    let val = interp.stack_pop().unwrap();
    let commits = match val {
        ForthicValue::Array(items) => items,
        other => panic!("expected Array of commits, got {other:?}"),
    };
    assert_eq!(commits.len(), 2);

    // Most recent commit first
    let first = match &commits[0] {
        ForthicValue::Record(r) => r,
        other => panic!("expected Record, got {other:?}"),
    };
    assert_eq!(
        first.get("author"),
        Some(&ForthicValue::String("Test Author".to_string()))
    );
    assert_eq!(
        first.get("subject"),
        Some(&ForthicValue::String(
            "fix(sandbox): handle file fds".to_string()
        ))
    );
    assert_eq!(
        first.get("label"),
        Some(&ForthicValue::String("sandbox".to_string()))
    );
    assert_eq!(
        first.get("files"),
        Some(&ForthicValue::Array(vec![ForthicValue::String(
            "sandbox.rs".to_string()
        )]))
    );
    assert!(first.get("hash").and_then(|v| v.as_string()).unwrap().len() >= 7);

    let second = match &commits[1] {
        ForthicValue::Record(r) => r,
        other => panic!("expected Record, got {other:?}"),
    };
    assert_eq!(
        second.get("label"),
        Some(&ForthicValue::String("verify".to_string()))
    );

    let _ = fs::remove_dir_all(&repo);
}
