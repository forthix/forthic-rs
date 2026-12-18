//! Phase 0 Spike A: Verify Linux Landlock enforces a read-only filesystem allowlist
//! on the host kernel (Fedora 45) without affecting the parent test runner thread.
#![cfg(target_os = "linux")]

use landlock::{
    Access, AccessFs, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus,
    ABI,
};
use std::fs;
use std::io::ErrorKind;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn landlock_enforces_readonly_allowlist_and_denies_outside_paths() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!(
        "forthic-landlock-spike-{}-{}",
        std::process::id(),
        nonce
    ));
    let allowed_dir = base.join("allowed");
    let outside_dir = base.join("outside");

    fs::create_dir_all(&allowed_dir).expect("create allowed dir");
    fs::create_dir_all(&outside_dir).expect("create outside dir");

    let allowed_file = allowed_dir.join("notes.txt");
    let blocked_write = allowed_dir.join("should-fail.txt");
    let outside_file = outside_dir.join("canary.txt");

    fs::write(&allowed_file, "hello from allowlist").expect("write allowed file");
    fs::write(&outside_file, "top secret canary").expect("write outside file");

    // Run Landlock restriction inside a dedicated thread so the parent test
    // thread retains permission to clean up the temporary directories afterward.
    let allowed_dir_clone = allowed_dir.clone();
    let allowed_file_clone = allowed_file.clone();
    let blocked_write_clone = blocked_write.clone();
    let outside_file_clone = outside_file.clone();

    let handle = std::thread::spawn(move || {
        let abi = ABI::V5;
        let status = Ruleset::default()
            .handle_access(AccessFs::from_all(abi))
            .expect("handle_access")
            .create()
            .expect("create ruleset")
            .add_rule(PathBeneath::new(
                PathFd::new(&allowed_dir_clone).expect("open allowed_dir fd"),
                AccessFs::from_read(abi),
            ))
            .expect("add_rule")
            .restrict_self()
            .expect("restrict_self");

        assert_ne!(
            status.ruleset,
            RulesetStatus::NotEnforced,
            "Landlock must be enforced on this Linux kernel (got {:?})",
            status.ruleset
        );

        // 1. Reading inside the allowlisted directory succeeds.
        let content =
            fs::read_to_string(&allowed_file_clone).expect("reading allowlisted file must succeed");
        assert_eq!(content, "hello from allowlist");

        // 2. Writing inside the read-only allowlisted directory fails with PermissionDenied.
        let write_err = fs::write(&blocked_write_clone, "nope")
            .expect_err("writing to read-only allowlist must fail");
        assert_eq!(
            write_err.kind(),
            ErrorKind::PermissionDenied,
            "expected PermissionDenied on write, got: {write_err:?}"
        );

        // 3. Reading a path outside the allowlist fails with PermissionDenied.
        let read_err = fs::read_to_string(&outside_file_clone)
            .expect_err("reading outside allowlist must fail");
        assert_eq!(
            read_err.kind(),
            ErrorKind::PermissionDenied,
            "expected PermissionDenied on outside read, got: {read_err:?}"
        );

        status.ruleset
    });

    let result = handle.join();

    // Always clean up temp directories from the unrestricted parent thread.
    let _ = fs::remove_dir_all(&base);

    let ruleset_status = result.expect("landlock worker thread panicked");
    assert_eq!(
        ruleset_status,
        RulesetStatus::FullyEnforced,
        "expected FullyEnforced on Fedora 45 kernel"
    );
}
