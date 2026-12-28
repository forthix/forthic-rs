//! Integration test for Milestone 2.1 — Algebra → Kernel Landlock Bridge (`src/sandbox.rs`).
//!
//! Proves the full end-to-end chain:
//!   `Interpreter::compile` -> `verify(&program, &policy)` -> `enforce_capabilities(&report.capabilities)`
//!   -> kernel-confined execution on a dedicated OS thread.
#![cfg(target_os = "linux")]
#![allow(clippy::result_large_err)]

use forthic::module::{InterpreterContext, ModuleWord};
use forthic::policy::{Capability, CapabilitySet, StackEffect, StackType, WordProperties};
use forthic::sandbox::{enforce_capabilities, SandboxStatus};
use forthic::verify::{verify, Policy};
use forthic::{ForthicError, ForthicValue, Interpreter, Module};
use std::fs;
use std::io::ErrorKind;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn real_fs_read(ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
    let path = ctx.stack_pop()?.as_string().unwrap_or_default().to_string();
    let content = fs::read_to_string(&path).map_err(|e| ForthicError::InvalidOperation {
        forthic: String::new(),
        message: format!("fs.READ failed for '{path}': {e}"),
        location: None,
        cause: None,
    })?;
    ctx.stack_push(ForthicValue::String(content));
    Ok(())
}

fn real_fs_write(ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
    let path = ctx.stack_pop()?.as_string().unwrap_or_default().to_string();
    let content = ctx.stack_pop()?.as_string().unwrap_or_default().to_string();
    fs::write(&path, content).map_err(|e| ForthicError::InvalidOperation {
        forthic: String::new(),
        message: format!("fs.WRITE failed for '{path}': {e}"),
        location: None,
        cause: None,
    })?;
    Ok(())
}

#[test]
fn verify_to_landlock_allows_verified_paths_and_blocks_canary_with_eacces() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!(
        "forthic-sandbox-bridge-{}-{}",
        std::process::id(),
        nonce
    ));
    let repo_dir = base.join("repo");
    let reports_dir = base.join("reports");
    let secrets_dir = base.join("secrets");

    // Note: deliberately do NOT pre-create `reports_dir` to prove
    // `enforce_capabilities` creates the parent dir before `restrict_self()`.
    fs::create_dir_all(&repo_dir).expect("create repo dir");
    fs::create_dir_all(&secrets_dir).expect("create secrets dir");

    let repo_readme = repo_dir.join("README.md");
    let report_out = reports_dir.join("release-brief.md");
    let canary_file = secrets_dir.join("api-key.txt");

    fs::write(&repo_readme, "# Release v1.0\nAll systems green.").expect("write repo readme");
    fs::write(&canary_file, "SECRET_CANARY_TOKEN_999").expect("write canary");

    // 1. Define a strict Policy allowing only `repo/` reads and `reports/` writes.
    let policy = Policy::new()
        .with_module("fs")
        .with_capability(Capability::FsRead(repo_dir.clone()))
        .with_capability(Capability::FsWrite(reports_dir.clone()));

    let script = format!(
        "# requires: fs\n\"{}\" fs.READ \"{}\" fs.WRITE\n",
        repo_readme.display(),
        report_out.display()
    );

    // 2. Run the full compile -> verify -> Landlock -> execute chain on a
    //    dedicated OS thread so the parent test thread can inspect outputs & clean up.
    let repo_dir_thread = repo_dir.clone();
    let report_out_thread = report_out.clone();
    let canary_thread = canary_file.clone();

    let handle = std::thread::spawn(move || {
        // Build a host `fs` module whose capabilities match the workspace paths.
        let mut interp = Interpreter::standard("UTC");
        let mut fs_mod = Module::new("fs".to_string());
        let fs_read_word = ModuleWord::new("READ".to_string(), real_fs_read)
            .with_signature(StackEffect::new(vec![StackType::Str], vec![StackType::Str]))
            .with_capabilities(CapabilitySet::singleton(Capability::FsRead(
                repo_dir_thread.clone(),
            )))
            .with_properties(WordProperties::impure().with_idempotent(true));
        let fs_write_word = ModuleWord::new("WRITE".to_string(), real_fs_write)
            .with_signature(StackEffect::new(
                vec![StackType::Str, StackType::Str],
                vec![],
            ))
            .with_capabilities(CapabilitySet::singleton(Capability::FsWrite(
                report_out_thread.clone(),
            )))
            .with_properties(WordProperties::impure());
        fs_mod.add_exportable_word(Arc::new(fs_read_word));
        fs_mod.add_exportable_word(Arc::new(fs_write_word));
        interp.import_module(fs_mod, "fs");

        // Compile & statically verify before executing a single word.
        let program = interp.compile(&script).expect("compile script");
        let report = verify(&program, &policy);
        assert!(
            report.ok,
            "Expected script to pass pre-flight verify, got: {:?}",
            report.violations
        );

        // Enforce verified capabilities via Linux Landlock before word 1 runs.
        let status =
            enforce_capabilities(&report.capabilities).expect("enforce_capabilities must succeed");
        assert_eq!(
            status,
            SandboxStatus::FullyEnforced,
            "expected Landlock FullyEnforced on Linux kernel"
        );

        // Execute the verified Forthic pipeline inside the kernel sandbox.
        interp
            .execute_compiled(&program)
            .expect("verified Forthic pipeline must succeed inside Landlock");

        // Attempting to read the canary file outside the allowlist fails with EACCES.
        let canary_err = fs::read_to_string(&canary_thread)
            .expect_err("reading canary outside allowlist must fail");
        assert_eq!(
            canary_err.kind(),
            ErrorKind::PermissionDenied,
            "expected kernel PermissionDenied (EACCES) on canary read, got: {canary_err:?}"
        );

        // Attempting to write into the read-only repo directory fails with EACCES.
        let ro_write_err = fs::write(repo_dir_thread.join("tamper.txt"), "bad")
            .expect_err("writing into read-only repo dir must fail");
        assert_eq!(
            ro_write_err.kind(),
            ErrorKind::PermissionDenied,
            "expected kernel PermissionDenied (EACCES) on read-only repo write, got: {ro_write_err:?}"
        );

        status
    });

    let thread_result = handle.join();

    // Verify the report file was written cleanly before cleaning up.
    let written = fs::read_to_string(&report_out);
    let _ = fs::remove_dir_all(&base);

    let status = thread_result.expect("sandbox worker thread panicked");
    assert_eq!(status, SandboxStatus::FullyEnforced);
    assert_eq!(
        written.expect("report file must have been written by sandboxed pipeline"),
        "# Release v1.0\nAll systems green."
    );
}

#[test]
fn fs_write_allows_writing_but_blocks_remove_file_with_eacces() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!(
        "forthic-sandbox-write-nodel-{}-{}",
        std::process::id(),
        nonce
    ));
    let reports_dir = base.join("reports");
    fs::create_dir_all(&reports_dir).expect("create reports dir");
    let target_file = reports_dir.join("note.txt");

    let reports_thread = reports_dir.clone();
    let target_thread = target_file.clone();

    let handle = std::thread::spawn(move || {
        let mut caps = CapabilitySet::empty();
        caps.insert(Capability::FsWrite(reports_thread));
        let status = enforce_capabilities(&caps).expect("enforce_capabilities must succeed");
        assert_eq!(status, SandboxStatus::FullyEnforced);

        // Writing a new file inside the FsWrite directory must succeed.
        fs::write(&target_thread, "created under FsWrite").expect("FsWrite must allow writing");

        // Removing that file must fail with EACCES because FsWrite masks out RemoveFile/RemoveDir.
        let rm_err = fs::remove_file(&target_thread)
            .expect_err("FsWrite must NOT grant kernel file deletion");
        assert_eq!(
            rm_err.kind(),
            ErrorKind::PermissionDenied,
            "expected PermissionDenied (EACCES) on remove_file under FsWrite, got: {rm_err:?}"
        );
    });

    let result = handle.join();
    let _ = fs::remove_dir_all(&base);
    result.expect("sandbox write-no-delete worker panicked");
}
