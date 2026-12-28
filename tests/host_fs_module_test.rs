//! Integration & Landlock tests for the 6-word Forthix OS `fs` host module:
//! `fs.LS`, `fs.RECENT`, `fs.READ`, `fs.GREP`, `fs.WRITE`, `fs.PATCH`, `fs.RM`
//! (plus backward-compatible `fs.LIST` and `Capability::FsDelete` isolation).

use forthic::modules::host::{fs_module, FsHostConfig};
use forthic::policy::{Capability, ExecContext, VecTraceSink};
use forthic::sandbox::enforce_capabilities;
use forthic::verify::{verify, Policy, VerifyViolation};
use forthic::{ForthicValue, Interpreter};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(prefix: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn as_arr(val: &ForthicValue) -> &[ForthicValue] {
    match val {
        ForthicValue::Array(a) => a,
        other => panic!("expected Array, got {other:?}"),
    }
}

fn as_rec(val: &ForthicValue) -> &indexmap::IndexMap<String, ForthicValue> {
    match val {
        ForthicValue::Record(r) => r,
        other => panic!("expected Record, got {other:?}"),
    }
}

fn interp_with_fs(cfg: FsHostConfig) -> Interpreter {
    let mut interp = Interpreter::standard("UTC");
    interp
        .register_host_module(fs_module(cfg), "fs")
        .expect("register fs");
    interp
}

#[test]
fn test_fs_ls_and_recent() {
    let root = temp_dir("fs-ls-recent");
    fs::create_dir_all(root.join("drafts")).unwrap();
    fs::write(root.join("a.txt"), "alpha").unwrap();
    fs::write(root.join("b.rs"), "fn main() {}").unwrap();
    fs::write(root.join("drafts/doc1.pdf"), "pdf1").unwrap();
    fs::write(root.join("drafts/doc2.pdf"), "pdf22").unwrap();
    fs::write(root.join("drafts/notes.md"), "md").unwrap();

    let mut interp = interp_with_fs(FsHostConfig::new(&root));

    // Zero-arg default `fs.LS`
    interp.run("fs.LS").unwrap();
    let val = interp.stack_pop().unwrap();
    let arr = as_arr(&val);
    assert_eq!(arr.len(), 3); // a.txt, b.rs, drafts
    let names: Vec<&str> = arr
        .iter()
        .map(|r| as_rec(r).get("name").unwrap().as_string().unwrap())
        .collect();
    assert_eq!(names, vec!["a.txt", "b.rs", "drafts"]);

    // Filtered & recursive `fs.LS`
    interp
        .run(r#"{ .dir "drafts" .glob "*.pdf" .files_only TRUE .by .size .desc TRUE } ~> fs.LS"#)
        .unwrap();
    let pdfs = interp.stack_pop().unwrap();
    let pdf_arr = as_arr(&pdfs);
    assert_eq!(pdf_arr.len(), 2);
    assert_eq!(
        as_rec(&pdf_arr[0])
            .get("name")
            .unwrap()
            .as_string()
            .unwrap(),
        "doc2.pdf"
    );

    // Zero-arg `fs.RECENT` (files_only=true, sorted by mtime desc)
    interp.run("fs.RECENT").unwrap();
    let recent = interp.stack_pop().unwrap();
    let rec_arr = as_arr(&recent);
    assert_eq!(rec_arr.len(), 2); // a.txt, b.rs (excludes `drafts` dir)
    for item in rec_arr {
        assert_eq!(as_rec(item).get("is_dir"), Some(&ForthicValue::Bool(false)));
    }

    // Parameterized `fs.RECENT`
    interp
        .run(r#"{ .dir "drafts" .limit 1 .glob "*.pdf" } ~> fs.RECENT"#)
        .unwrap();
    let top_pdf = interp.stack_pop().unwrap();
    assert_eq!(as_arr(&top_pdf).len(), 1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_fs_read_lines_and_grep() {
    let root = temp_dir("fs-read-grep");
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join(".git/config"), "TODO: should be skipped").unwrap();
    fs::write(root.join("binary.bin"), b"TODO\x00binary").unwrap();
    fs::write(
        root.join("notes.txt"),
        "line1\nline2 TODO\nline3\nline4 TODO\nline5",
    )
    .unwrap();

    let mut interp = interp_with_fs(FsHostConfig::new(&root));

    // `fs.READ` with 1-indexed inclusive `.lines [2 4]`
    interp
        .run(r#""notes.txt" { .lines [2 4] } ~> fs.READ"#)
        .unwrap();
    assert_eq!(
        interp.stack_pop().unwrap(),
        ForthicValue::String("line2 TODO\nline3\nline4 TODO".to_string())
    );

    // `fs.GREP` skips `.git/` and binary files
    interp
        .run(r#""TODO" { .dir "." .glob "*" .regex FALSE .limit 10 } ~> fs.GREP"#)
        .unwrap();
    let matches = interp.stack_pop().unwrap();
    let arr = as_arr(&matches);
    assert_eq!(arr.len(), 2);
    let m0 = as_rec(&arr[0]);
    assert_eq!(
        m0.get("path"),
        Some(&ForthicValue::String("notes.txt".to_string()))
    );
    assert_eq!(m0.get("line"), Some(&ForthicValue::Int(2)));
    assert_eq!(
        m0.get("text"),
        Some(&ForthicValue::String("line2 TODO".to_string()))
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_fs_write_append_and_patch() {
    let root = temp_dir("fs-write-patch");
    fs::create_dir_all(root.join("reports")).unwrap();

    let cfg = FsHostConfig::new(&root)
        .with_read_paths([root.clone()])
        .with_write_paths([root.join("reports")]);
    let mut interp = interp_with_fs(cfg);

    // Write + append
    interp
        .run(r#""hello" "reports/log.md" fs.WRITE "\nworld" "reports/log.md" { .append TRUE } ~> fs.WRITE"#)
        .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("reports/log.md")).unwrap(),
        "hello\nworld"
    );

    // Exact single-match `fs.PATCH`
    interp
        .run(r#""world" "forthix" "reports/log.md" fs.PATCH"#)
        .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("reports/log.md")).unwrap(),
        "hello\nforthix"
    );

    // Missing target fails loudly
    let err_missing = interp
        .run(r#""nope" "x" "reports/log.md" fs.PATCH"#)
        .unwrap_err();
    assert!(err_missing.to_string().contains("not found"));

    // Ambiguous (>1 match) fails loudly
    fs::write(root.join("reports/dup.md"), "foo bar foo").unwrap();
    let err_dup = interp
        .run(r#""foo" "baz" "reports/dup.md" fs.PATCH"#)
        .unwrap_err();
    assert!(err_dup.to_string().contains("matched 2 times"));

    // Dry-run skips disk mutation and records trace detail
    let trace = Arc::new(VecTraceSink::new());
    interp.set_trace_sink(Some(trace.clone()));
    interp.set_exec_context(ExecContext::new().with_dry_run(true));
    interp
        .run(r#""forthix" "dry" "reports/log.md" fs.PATCH"#)
        .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("reports/log.md")).unwrap(),
        "hello\nforthix"
    );
    assert!(trace.events().iter().any(|e| e
        .detail
        .as_deref()
        .unwrap_or("")
        .contains("planned patch")));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_fs_rm_isolated_by_fs_delete_capability_and_landlock() {
    let root = temp_dir("fs-rm-isolation");
    let reports = root.join("reports");
    let scratch = root.join("scratch");
    fs::create_dir_all(&reports).unwrap();
    fs::create_dir_all(scratch.join("sub")).unwrap();
    fs::write(reports.join("keep.md"), "important").unwrap();
    fs::write(scratch.join("old.txt"), "delete me").unwrap();
    fs::write(scratch.join("sub/nested.txt"), "nested").unwrap();

    // 1. Policy with `fs_write` ONLY (no `fs_delete`) MUST block `fs.RM` pre-flight!
    let write_only_policy = Policy::from_toml(&format!(
        r#"
modules = ["fs"]
[capabilities]
fs_read = ["{}"]
fs_write = ["{}"]
"#,
        root.display(),
        reports.display()
    ))
    .unwrap();

    let interp_write_only = interp_with_fs(
        FsHostConfig::new(&root)
            .with_read_paths([root.clone()])
            .with_write_paths([reports.clone()]),
    );
    let rm_prog = interp_write_only
        .compile("# requires: fs\n\"reports/keep.md\" fs.RM")
        .unwrap();
    let report = verify(&rm_prog, &write_only_policy);
    assert!(
        !report.ok,
        "fs_write policy must NOT permit fs.RM; got: {}",
        report.summary
    );
    assert!(report.violations.iter().any(|v| matches!(
        v,
        VerifyViolation::DisallowedCapability {
            word,
            capability: Capability::FsDelete(_),
            ..
        } if word == "fs.RM"
    )));

    // 2. Policy with explicit `fs_delete = [scratch]` allows deleting inside `scratch` under Landlock
    let delete_policy = Policy::from_toml(&format!(
        r#"
modules = ["fs"]
[capabilities]
fs_delete = ["{}"]
"#,
        scratch.display()
    ))
    .unwrap();

    let root_clone = root.clone();
    let scratch_clone = scratch.clone();
    let reports_clone = reports.clone();
    let handle = std::thread::spawn(move || {
        let mut interp = interp_with_fs(
            FsHostConfig::new(&root_clone).with_delete_paths([scratch_clone.clone()]),
        );
        let prog = interp
            .compile(
                r#"# requires: fs
"scratch/old.txt" fs.RM
"scratch/sub" { .recursive TRUE } ~> fs.RM"#,
            )
            .unwrap();
        let rep = verify(&prog, &delete_policy);
        assert!(
            rep.ok,
            "expected fs.RM under fs_delete to verify: {:?}",
            rep.violations
        );

        let _status = enforce_capabilities(&rep.capabilities).expect("enforce landlock");
        interp.execute_compiled(&prog).expect("execute fs.RM");

        // Under Landlock, attempting to remove a file in `reports/` directly fails with EACCES
        #[cfg(all(target_os = "linux", feature = "sandbox"))]
        {
            let err = fs::remove_file(Path::new(&reports_clone).join("keep.md")).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        }
    });
    handle.join().unwrap();

    assert!(!scratch.join("old.txt").exists());
    assert!(!scratch.join("sub").exists());
    assert!(reports.join("keep.md").exists());

    let _ = fs::remove_dir_all(&root);
}
