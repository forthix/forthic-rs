//! CLI integration tests for `forthix` (`verify`, `plan`, `run`, `demo`).

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn forthix_bin() -> &'static str {
    env!("CARGO_BIN_EXE_forthix")
}

fn setup_cli_workspace(prefix: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("{prefix}-{}-{nonce}", std::process::id()));
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();

    let run_git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_AUTHOR_NAME", "CLI Tester")
            .env("GIT_AUTHOR_EMAIL", "cli@forthix.com")
            .env("GIT_COMMITTER_NAME", "CLI Tester")
            .env("GIT_COMMITTER_EMAIL", "cli@forthix.com")
            .status()
            .expect("spawn git");
        assert!(status.success(), "git {:?} failed", args);
    };
    run_git(&["init", "-q"]);
    fs::write(repo.join("verify.rs"), "// verify").unwrap();
    run_git(&["add", "verify.rs"]);
    run_git(&["commit", "-q", "-m", "feat(verify): cli test commit"]);

    let fixture = root.join("issues.json");
    fs::write(
        &fixture,
        r#"[
            {
                "number": 1,
                "title": "CLI verify test issue",
                "state": "open",
                "user": { "login": "alice" },
                "labels": [{ "name": "verify" }],
                "body": "Test issue body"
            }
        ]"#,
    )
    .unwrap();

    let policy_path = root.join("policy.toml");
    fs::write(
        &policy_path,
        format!(
            r#"
modules = ["git", "github", "fs", "llm"]
forbidden_tag_pairs = [["untrusted:input", "secret:read"]]

[capabilities]
fs_read = ["{}"]
fs_write = ["{}"]
net = ["api.github.com"]
llm_ask = true
process_exec = ["git"]
"#,
            repo.display(),
            repo.join("reports").display()
        ),
    )
    .unwrap();

    let script_path = root.join("hero.forthic");
    fs::write(
        &script_path,
        r#"
# requires: git, github, fs, llm
14 DAYS AGO git.LOG                                    .commits STORE
"forthic/forthic-rs" "open" github.ISSUES              .issues  STORE
.commits LOAD .issues LOAD  "label" JOIN-BY            .joined  STORE
.joined LOAD "Draft release notes & highlight open risks" llm.ASK  "reports/release-brief.md" fs.WRITE
"#,
    )
    .unwrap();

    (root, repo, policy_path, script_path)
}

#[test]
fn test_forthix_verify_pass_and_disallowed_module_fail() {
    let (root, repo, policy_path, script_path) = setup_cli_workspace("forthix-cli-verify");

    // 1. Passing verification
    let out = Command::new(forthix_bin())
        .args([
            "verify",
            script_path.to_str().unwrap(),
            "--policy",
            policy_path.to_str().unwrap(),
            "--repo",
            repo.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run forthix verify");

    assert!(
        out.status.success(),
        "expected verify pass, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["ok"], true);
    assert!(json["summary"].as_str().unwrap().starts_with("VERIFIED:"));

    // 2. Failing verification (disallowed module `# requires: net`)
    let bad_script = root.join("bad.forthic");
    fs::write(&bad_script, "# requires: net\n1 2 +\n").unwrap();
    let bad_out = Command::new(forthix_bin())
        .args([
            "verify",
            bad_script.to_str().unwrap(),
            "--policy",
            policy_path.to_str().unwrap(),
            "--repo",
            repo.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run forthix verify bad");

    assert!(
        !bad_out.status.success(),
        "disallowed module must exit non-zero"
    );
    let bad_json: serde_json::Value = serde_json::from_slice(&bad_out.stdout).unwrap();
    assert_eq!(bad_json["ok"], false);
    assert!(bad_json["summary"]
        .as_str()
        .unwrap()
        .starts_with("BLOCKED:"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_forthix_plan_and_run_with_crystallize() {
    let (root, repo, policy_path, script_path) = setup_cli_workspace("forthix-cli-run");
    let fixture = root.join("issues.json");
    let db_path = root.join("crystallize.sqlite");
    let out_file = repo.join("reports/release-brief.md");

    // 1. `forthix plan` runs dry-run without touching disk
    let plan_out = Command::new(forthix_bin())
        .args([
            "plan",
            script_path.to_str().unwrap(),
            "--policy",
            policy_path.to_str().unwrap(),
            "--repo",
            repo.to_str().unwrap(),
            "--fixture",
            fixture.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run forthix plan");

    assert!(
        plan_out.status.success(),
        "plan failed: {}",
        String::from_utf8_lossy(&plan_out.stderr)
    );
    assert!(!out_file.exists(), "forthix plan must NOT write to disk");
    let plan_json: serde_json::Value = serde_json::from_slice(&plan_out.stdout).unwrap();
    assert_eq!(plan_json["ok"], true);
    assert_eq!(plan_json["dry_run"], true);

    // 2. `forthix run` verifies, enforces Landlock, writes report, and crystallizes to SQLite
    let run_out = Command::new(forthix_bin())
        .args([
            "run",
            script_path.to_str().unwrap(),
            "--policy",
            policy_path.to_str().unwrap(),
            "--repo",
            repo.to_str().unwrap(),
            "--fixture",
            fixture.to_str().unwrap(),
            "--crystallize-db",
            db_path.to_str().unwrap(),
            "--intent",
            "Draft release notes and highlight open risks",
            "--json",
        ])
        .output()
        .expect("run forthix run");

    assert!(
        run_out.status.success(),
        "run failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );
    let run_json: serde_json::Value = serde_json::from_slice(&run_out.stdout).unwrap();
    assert_eq!(run_json["ok"], true);
    assert_eq!(run_json["llm_calls"], 1);
    assert_eq!(run_json["plumbing_tokens"], 0);
    assert!(run_json["saved_id"].as_i64().is_some());
    assert!(
        out_file.exists(),
        "forthix run must create reports/release-brief.md"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_forthix_demo_runs_offline_v1_through_v4() {
    let out = Command::new(forthix_bin())
        .args(["demo", "--json"])
        .output()
        .expect("run forthix demo");

    assert!(
        out.status.success(),
        "demo failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["ok"], true);
    assert!(json["v1_summary"]
        .as_str()
        .unwrap()
        .starts_with("VERIFIED:"));
    assert_eq!(json["v1_saved_hits"], 2);
    assert!(json["v2_blocked_summary"]
        .as_str()
        .unwrap()
        .starts_with("BLOCKED:"));
    #[cfg(target_os = "linux")]
    assert_eq!(json["v2_kernel_eacces_verified"], true);
    assert!(json["v3_summary"]
        .as_str()
        .unwrap()
        .starts_with("VERIFIED:"));
    assert!(json["v3_high_priority_json"]
        .as_str()
        .unwrap()
        .contains("Harden lethal-trifecta"));
    assert!(!json["v4_planned_actions"].as_array().unwrap().is_empty());
}

#[test]
fn test_telemetry_default_off_and_opt_in_jsonl() {
    let (root, repo, policy_path, script_path) = setup_cli_workspace("forthix-cli-telemetry");
    let fixture_path = root.join("issues.json");
    let fake_home = root.join("home");
    fs::create_dir_all(&fake_home).unwrap();

    // 1. Default OFF: no telemetry file created under HOME/.local/state/forthix/
    let out_off = Command::new(forthix_bin())
        .env("HOME", &fake_home)
        .env_remove("FORTHIX_TELEMETRY")
        .env_remove("FORTHIX_TELEMETRY_LOG")
        .args([
            "verify",
            script_path.to_str().unwrap(),
            "--policy",
            policy_path.to_str().unwrap(),
            "--repo",
            repo.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run forthix verify with telemetry default off");
    assert!(out_off.status.success());
    assert!(
        !fake_home
            .join(".local/state/forthix/telemetry.jsonl")
            .exists(),
        "telemetry must be default OFF"
    );

    // 2. Opt-in via FORTHIX_TELEMETRY_LOG + FORTHIX_LLM_CMD
    let telemetry_path = root.join("telemetry.jsonl");
    let out_on = Command::new(forthix_bin())
        .env("FORTHIX_TELEMETRY_LOG", &telemetry_path)
        .env("FORTHIX_LLM_CMD", "printf 'CLI_BACKEND_OK'")
        .args([
            "run",
            script_path.to_str().unwrap(),
            "--policy",
            policy_path.to_str().unwrap(),
            "--repo",
            repo.to_str().unwrap(),
            "--fixture",
            fixture_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run forthix run with opt-in telemetry and FORTHIX_LLM_CMD");
    assert!(
        out_on.status.success(),
        "run failed: {}",
        String::from_utf8_lossy(&out_on.stderr)
    );
    assert_eq!(
        fs::read_to_string(repo.join("reports/release-brief.md")).unwrap(),
        "CLI_BACKEND_OK"
    );

    let log_text = fs::read_to_string(&telemetry_path).expect("telemetry JSONL created");
    let lines: Vec<&str> = log_text.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), 1);
    let rec: serde_json::Value = serde_json::from_str(lines[0]).expect("valid JSONL record");
    assert!(rec["ts"].as_str().is_some());
    assert_eq!(rec["surface"], "cli");
    assert_eq!(rec["action"], "run");
    assert_eq!(rec["ok"], true);
    assert_eq!(rec["stage"], "run");
    assert!(rec["error_summary"].is_null());
    assert!(rec["duration_ms"].as_f64().is_some());
    assert_eq!(rec["saved_hit"], false);
    assert!(rec["loc"].as_u64().unwrap() >= 4);
    assert!(rec["words_used"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str() == Some("llm.ASK")));
    // Verify no raw file content or prompt text leaked into telemetry
    assert!(!log_text.contains("CLI_BACKEND_OK"));
    assert!(!log_text.contains("Draft release notes"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_forthix_init_vocab_and_zero_flag_inline_run() {
    let (root, repo, _policy_path, _script_path) = setup_cli_workspace("forthix-cli-ergonomics");
    fs::write(repo.join("notes.md"), "hello notes").unwrap();

    // 1. `forthix init` creates `.forthix/policy.toml`
    let init_out = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["init"])
        .output()
        .expect("run forthix init");
    assert!(
        init_out.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&init_out.stderr)
    );
    assert!(repo.join(".forthix/policy.toml").exists());

    // Refuses to overwrite without `--force`
    let init_again = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["init"])
        .output()
        .expect("run forthix init again");
    assert!(!init_again.status.success());

    // Overwrites cleanly with `--force`
    let init_force = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["init", "--force"])
        .output()
        .expect("run forthix init --force");
    assert!(init_force.status.success());

    // 2. `forthix vocab --json` masks out fs.WRITE/fs.PATCH/fs.RM under read-only policy
    let vocab_out = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["vocab", "--json"])
        .output()
        .expect("run forthix vocab");
    assert!(vocab_out.status.success());
    let vocab_json: serde_json::Value = serde_json::from_slice(&vocab_out.stdout).unwrap();
    let fs_words = vocab_json["host"]["fs"].as_array().unwrap();
    let fs_text: Vec<&str> = fs_words.iter().map(|v| v.as_str().unwrap()).collect();
    assert!(fs_text.iter().any(|l| l.starts_with("fs.RECENT ")));
    assert!(fs_text.iter().any(|l| l.starts_with("fs.LS ")));
    assert!(!fs_text.iter().any(|l| l.starts_with("fs.WRITE ")));
    assert!(!fs_text.iter().any(|l| l.starts_with("fs.RM ")));

    // 3. Zero-flag inline `forthix verify "fs.RECENT"`
    let ver_out = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["verify", "fs.RECENT"])
        .output()
        .expect("run zero-flag verify");
    assert!(
        ver_out.status.success(),
        "verify failed: {}",
        String::from_utf8_lossy(&ver_out.stderr)
    );

    // 4. Zero-flag inline `forthix run "fs.RECENT"` -> aligned table on stdout, compact receipt on stderr
    let run_out = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["run", "fs.RECENT"])
        .output()
        .expect("run zero-flag fs.RECENT");
    assert!(
        run_out.status.success(),
        "run failed: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let stdout_str = String::from_utf8_lossy(&run_out.stdout);
    let stderr_str = String::from_utf8_lossy(&run_out.stderr);
    assert!(stdout_str.contains("name") && stdout_str.contains("mtime"));
    assert!(stdout_str.contains("notes.md"));
    assert!(stderr_str.contains("✓ VERIFIED"));
    assert!(
        !stdout_str.contains("\x1b["),
        "piped stdout must not contain ANSI escapes"
    );
    assert!(
        !stderr_str.contains("\x1b["),
        "piped stderr must not contain ANSI escapes"
    );

    // 4b. `-v` prints the full boxed Per-Run Receipt on stderr
    let verbose_out = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["run", "-v", "fs.RECENT"])
        .output()
        .expect("run -v fs.RECENT");
    assert!(verbose_out.status.success());
    assert!(String::from_utf8_lossy(&verbose_out.stderr).contains("Per-Run Receipt"));

    // 4c. `forthix demo` human output has zero raw `/tmp/` paths and zero ANSI when piped
    let demo_human = Command::new(forthix_bin())
        .args(["demo"])
        .output()
        .expect("run forthix demo human");
    assert!(demo_human.status.success());
    let demo_str = String::from_utf8_lossy(&demo_human.stdout);
    assert!(demo_str.contains("Offline Proof"));
    assert!(demo_str.contains("Lethal Trifecta Exfiltration Attack"));
    assert!(
        !demo_str.contains("/tmp/"),
        "demo output must not leak raw /tmp/ paths"
    );
    assert!(
        !demo_str.contains("\x1b["),
        "piped demo output must not contain ANSI escapes"
    );

    // 5. `-q` suppresses receipt on stderr while keeping stdout table
    let quiet_out = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["run", "-q", "fs.RECENT"])
        .output()
        .expect("run -q fs.RECENT");
    assert!(quiet_out.status.success());
    assert!(String::from_utf8_lossy(&quiet_out.stdout).contains("notes.md"));
    assert!(String::from_utf8_lossy(&quiet_out.stderr).trim().is_empty());

    // 6. `--json` includes real JSON `"result"` array
    let json_out = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["run", "fs.RECENT", "--json"])
        .output()
        .expect("run --json fs.RECENT");
    assert!(json_out.status.success());
    let run_json: serde_json::Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(run_json["ok"], true);
    let arr = run_json["result"]
        .as_array()
        .expect("result must be JSON array");
    assert!(arr.iter().any(|r| r["name"] == "notes.md"));

    // 7. `-e` inline pure Forthic works even with default-deny policy (no policy.toml)
    let pure_dir = root.join("pure_only");
    fs::create_dir_all(&pure_dir).unwrap();
    let eval_out = Command::new(forthix_bin())
        .current_dir(&pure_dir)
        .args(["run", "-q", "-e", "2 3 +"])
        .output()
        .expect("run -e pure math");
    assert!(eval_out.status.success());
    assert_eq!(String::from_utf8_lossy(&eval_out.stdout).trim(), "5");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_forthix_repl_piped_multiturn_save_undo_and_policy_block() {
    use std::io::Write;
    use std::process::Stdio;

    let (root, repo, _policy_path, _script_path) = setup_cli_workspace("forthix-repl-test");
    fs::write(repo.join("nonempty.md"), "hello repl").unwrap();
    fs::write(repo.join("empty.md"), "").unwrap();

    // Initialize read-only `.forthix/policy.toml`
    let init = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["init"])
        .output()
        .expect("run forthix init");
    assert!(init.status.success());

    // 1. Multi-turn piped session: fs.RECENT -> FILTER -> /0 -> /doc -> /undo -> /save -> /clear -> invoke saved word -> /quit
    let script = "\
fs.RECENT
( .size GET 0 > ) FILTER
/0
/doc fs.RECENT
/save NONEMPTY-RECENT Find non-empty recent files
/undo
/clear
NONEMPTY-RECENT
/quit
";
    let mut child = Command::new(forthix_bin())
        .current_dir(&repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn forthix repl");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let out = child.wait_with_output().expect("wait for repl");
    assert!(
        out.status.success(),
        "repl failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("forthix REPL"));
    assert!(stdout.contains("nonempty.md"));
    assert!(stdout.contains("fs.RECENT"));
    assert!(stdout.contains("Saved NONEMPTY-RECENT"));
    assert!(stdout.contains("(undid last turn)"));
    assert!(repo.join(".forthix/words.sqlite").exists());

    // 2. Policy block leaves persistent stack untouched
    let block_script = "\
2 3 +
\"hack\" \"nonempty.md\" fs.WRITE
/stack
/quit
";
    let mut child2 = Command::new(forthix_bin())
        .current_dir(&repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn forthix repl for block test");
    child2
        .stdin
        .take()
        .unwrap()
        .write_all(block_script.as_bytes())
        .unwrap();
    let out2 = child2.wait_with_output().expect("wait for repl 2");
    assert!(out2.status.success());
    let stderr2 = String::from_utf8_lossy(&out2.stderr);
    let stdout2 = String::from_utf8_lossy(&out2.stdout);
    assert!(
        stderr2.contains("BLOCKED"),
        "expected BLOCKED on stderr, got: {stderr2}"
    );
    assert!(
        stdout2.contains("[0] Int  5"),
        "stack should remain untouched: {stdout2}"
    );

    // 3. Transactional nestable `/try`, `/0`, `/redo`, `/commit`, and `/discard`
    let ergonomics_script = "\
/doc /save
/doc /discard
fs.RECENT
/try ( .size GET 0 > ) FILTER
/0
/redo ( .size GET 5 > ) FILTER
/commit
/try [ 99 ]
/discard
/try ( 0 + ) MAP
/try 100
/discard
/try 200
/commit
/commit
/quit
";
    let mut child3 = Command::new(forthix_bin())
        .current_dir(&repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn forthix repl for transactional try/commit/discard test");
    child3
        .stdin
        .take()
        .unwrap()
        .write_all(ergonomics_script.as_bytes())
        .unwrap();
    let out3 = child3.wait_with_output().expect("wait for repl 3");
    assert!(
        out3.status.success(),
        "repl 3 failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out3.stdout),
        String::from_utf8_lossy(&out3.stderr)
    );
    let stdout3 = String::from_utf8_lossy(&out3.stdout);
    // `/doc /save` and `/doc /discard`
    assert!(stdout3.contains("/save <NAME> [intent...]"));
    assert!(stdout3.contains("Discard the active /try branch"));
    // `/try` -> `/0` renders table -> `/redo` updates trial -> `/commit` replays live
    assert!(stdout3.contains("[try 0] List(1)"));
    assert!(stdout3.contains("nonempty.md"));
    assert!(stdout3.contains("✓ COMMITTED"));
    // `/try` -> `/discard` restores stack
    assert!(stdout3.contains("Discarded /try branch — restored stack."));
    // Nested `/try` -> `/try` -> `/commit` merges into parent (depth 1), then `/commit` replays live
    assert!(stdout3.contains("✓ MERGED"));
    assert!(stdout3.contains("[0] Int  200"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_forthix_cli_save_flag_preloads_in_vocab_and_composes() {
    let (root, repo, _policy_path, _script_path) = setup_cli_workspace("forthix-cli-save-compose");
    fs::write(
        repo.join("issues.json"),
        r#"[
            { "id": 1, "priority": "P0", "owner": "alice" },
            { "id": 2, "priority": "P1", "owner": "bob" },
            { "id": 3, "priority": "P0", "owner": "carol" }
        ]"#,
    )
    .unwrap();

    // Initialize `.forthix/policy.toml` (read-only fs + git)
    let init = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["init"])
        .output()
        .expect("run forthix init");
    assert!(init.status.success());

    // 1. Save a named word via `forthix run --save RELEASE-AUDIT`
    let save_out = Command::new(forthix_bin())
        .current_dir(&repo)
        .args([
            "run",
            "--save",
            "RELEASE-AUDIT",
            "--intent",
            "Load release audit issues",
            "--json",
            "# requires: fs\n\"issues.json\" fs.READ FROM-JSON",
        ])
        .output()
        .expect("run forthix run --save");
    assert!(
        save_out.status.success(),
        "save failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&save_out.stdout),
        String::from_utf8_lossy(&save_out.stderr)
    );
    let save_json: serde_json::Value = serde_json::from_slice(&save_out.stdout).unwrap();
    assert_eq!(save_json["ok"], true);
    assert_eq!(save_json["saved_name"], "RELEASE-AUDIT");
    assert!(save_json["saved_id"].as_i64().is_some());
    assert!(repo.join(".forthix/words.sqlite").exists());

    // 2. `forthix vocab` lists RELEASE-AUDIT under [saved]
    let vocab_human = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["vocab"])
        .output()
        .expect("run forthix vocab");
    assert!(vocab_human.status.success());
    let vocab_str = String::from_utf8_lossy(&vocab_human.stdout);
    assert!(vocab_str.contains("[saved]"));
    assert!(vocab_str.contains("RELEASE-AUDIT"));

    // 3. `forthix verify` and `forthix run` automatically preload and compose RELEASE-AUDIT
    let ver_out = Command::new(forthix_bin())
        .current_dir(&repo)
        .args([
            "verify",
            "RELEASE-AUDIT ( .priority GET \"P0\" == ) FILTER COUNT",
        ])
        .output()
        .expect("verify composed saved word");
    assert!(
        ver_out.status.success(),
        "verify composed failed: {}",
        String::from_utf8_lossy(&ver_out.stderr)
    );

    let run_out = Command::new(forthix_bin())
        .current_dir(&repo)
        .args([
            "run",
            "-q",
            "RELEASE-AUDIT ( .priority GET \"P0\" == ) FILTER COUNT",
        ])
        .output()
        .expect("run composed saved word");
    assert!(
        run_out.status.success(),
        "run composed failed: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run_out.stdout).trim(), "2");

    // 4. Save word B that calls word A (RELEASE-AUDIT), bump B's hit count higher than A,
    //    then reload from a fresh interpreter and execute B cleanly.
    let save_b = Command::new(forthix_bin())
        .current_dir(&repo)
        .args([
            "run",
            "--save",
            "P0-COUNT",
            "--intent",
            "Count P0 blockers from RELEASE-AUDIT",
            "RELEASE-AUDIT ( .priority GET \"P0\" == ) FILTER COUNT",
        ])
        .output()
        .expect("save composed word P0-COUNT");
    assert!(
        save_b.status.success(),
        "saving P0-COUNT failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&save_b.stdout),
        String::from_utf8_lossy(&save_b.stderr)
    );

    // Save P0-COUNT a second time to bump its hits above RELEASE-AUDIT (proving hits DESC doesn't break preload order)
    let save_b2 = Command::new(forthix_bin())
        .current_dir(&repo)
        .args([
            "run",
            "--save",
            "P0-COUNT",
            "--intent",
            "Count P0 blockers from RELEASE-AUDIT",
            "RELEASE-AUDIT ( .priority GET \"P0\" == ) FILTER COUNT",
        ])
        .output()
        .expect("bump P0-COUNT hits");
    assert!(save_b2.status.success());

    // Fresh CLI invocation executes P0-COUNT directly
    let run_b = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["run", "-q", "P0-COUNT"])
        .output()
        .expect("run P0-COUNT from fresh process");
    assert!(
        run_b.status.success(),
        "run P0-COUNT failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run_b.stdout),
        String::from_utf8_lossy(&run_b.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run_b.stdout).trim(), "2");

    let _ = fs::remove_dir_all(&root);
}
