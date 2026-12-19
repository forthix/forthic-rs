//! Integration tests for `forthix mcp` stdio JSON-RPC 2.0 MCP server.
//!
//! Exercises `initialize`, `notifications/initialized`, `tools/list`, and
//! `tools/call` for `forthix_vocab`, `forthix_verify` (pass + V2 reject),
//! and `forthix_run` (with Landlock + SQLite crystallization + 0-token replay)
//! over piped stdin/stdout.

use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn forthix_bin() -> &'static str {
    env!("CARGO_BIN_EXE_forthix")
}

fn setup_mcp_workspace() -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("forthix-mcp-{}-{nonce}", std::process::id()));
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();

    let run_git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_AUTHOR_NAME", "MCP Tester")
            .env("GIT_AUTHOR_EMAIL", "mcp@forthix.com")
            .env("GIT_COMMITTER_NAME", "MCP Tester")
            .env("GIT_COMMITTER_EMAIL", "mcp@forthix.com")
            .status()
            .expect("spawn git");
        assert!(status.success(), "git {:?} failed", args);
    };
    run_git(&["init", "-q"]);
    fs::write(repo.join("verify.rs"), "// verify").unwrap();
    run_git(&["add", "verify.rs"]);
    run_git(&["commit", "-q", "-m", "feat(verify): mcp test commit"]);

    let fixture = root.join("issues.json");
    fs::write(
        &fixture,
        r#"[
            {
                "number": 7,
                "title": "MCP integration test issue",
                "state": "open",
                "user": { "login": "alice" },
                "labels": [{ "name": "verify" }],
                "body": "Body text"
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

    let db_path = root.join("crystallize.sqlite");
    (root, repo, policy_path, fixture, db_path)
}

#[test]
fn test_forthix_mcp_stdio_end_to_end() {
    let (root, repo, policy_path, fixture, db_path) = setup_mcp_workspace();

    let mut child = Command::new(forthix_bin())
        .args([
            "mcp",
            "--policy",
            policy_path.to_str().unwrap(),
            "--repo",
            repo.to_str().unwrap(),
            "--fixture",
            fixture.to_str().unwrap(),
            "--crystallize-db",
            db_path.to_str().unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn forthix mcp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    fn send_rpc(
        stdin: &mut ChildStdin,
        stdout: &mut BufReader<ChildStdout>,
        req: Value,
    ) -> Value {
        writeln!(stdin, "{req}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).expect("valid JSON-RPC response")
    }

    // 1. initialize
    let init_resp = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "test", "version": "0.1" } }
        }),
    );
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "forthix");

    // 1b. notifications/initialized (no id -> must NOT emit a response)
    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
    )
    .unwrap();
    stdin.flush().unwrap();

    // 2. tools/list
    let list_resp = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    );
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["forthix_vocab", "forthix_verify", "forthix_run"]);

    // 3. tools/call -> forthix_vocab
    let vocab_resp = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "forthix_vocab", "arguments": {} }
        }),
    );
    assert_eq!(vocab_resp["result"]["isError"], false);
    let vocab_payload: Value =
        serde_json::from_str(vocab_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(vocab_payload["ok"], true);
    assert!(vocab_payload["flow_pattern"]
        .as_str()
        .unwrap()
        .contains("JOIN-BY"));
    let word_names: Vec<&str> = vocab_payload["words"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["name"].as_str().unwrap())
        .collect();
    assert!(word_names.contains(&"git.LOG"));
    assert!(word_names.contains(&"github.ISSUES"));
    assert!(word_names.contains(&"fs.WRITE"));
    assert!(word_names.contains(&"llm.ASK"));

    // 4. tools/call -> forthix_verify (pass)
    let hero_code = r#"
# requires: git, github, fs, llm
14 DAYS AGO git.LOG                                    .commits STORE
"forthic/forthic-rs" "open" github.ISSUES              .issues  STORE
.commits LOAD .issues LOAD  "label" JOIN-BY            .joined  STORE
.joined LOAD "Draft release notes & highlight open risks" llm.ASK  "reports/release-brief.md" fs.WRITE
"#;
    let verify_ok = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "forthix_verify", "arguments": { "code": hero_code } }
        }),
    );
    assert_eq!(verify_ok["result"]["isError"], false);
    let v_ok_payload: Value =
        serde_json::from_str(verify_ok["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(v_ok_payload["ok"], true);
    assert!(v_ok_payload["summary"]
        .as_str()
        .unwrap()
        .starts_with("VERIFIED:"));

    // 5. tools/call -> forthix_verify (reject disallowed module)
    let verify_bad = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "forthix_verify", "arguments": { "code": "# requires: net\n1 2 +" } }
        }),
    );
    assert_eq!(verify_bad["result"]["isError"], true);
    let v_bad_payload: Value =
        serde_json::from_str(verify_bad["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(v_bad_payload["ok"], false);
    assert!(v_bad_payload["summary"]
        .as_str()
        .unwrap()
        .starts_with("BLOCKED:"));

    // 6. tools/call -> forthix_run (first run crystallizes to SQLite + enforces Landlock)
    let run_resp = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "forthix_run",
                "arguments": {
                    "code": hero_code,
                    "intent": "Draft release notes and highlight open risks"
                }
            }
        }),
    );
    assert_eq!(run_resp["result"]["isError"], false);
    let run_payload: Value =
        serde_json::from_str(run_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(run_payload["ok"], true);
    assert_eq!(run_payload["crystallized_hit"], false);
    assert!(run_payload["crystallized_id"].as_i64().is_some());
    assert!(repo.join("reports/release-brief.md").exists());

    // 7. tools/call -> forthix_run (repeat run by intent alone -> 0-token crystallized replay!)
    let replay_resp = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "forthix_run",
                "arguments": {
                    "intent": "release notes open risks"
                }
            }
        }),
    );
    assert_eq!(replay_resp["result"]["isError"], false);
    let replay_payload: Value =
        serde_json::from_str(replay_resp["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(replay_payload["ok"], true);
    assert_eq!(replay_payload["crystallized_hit"], true);
    assert_eq!(replay_payload["plumbing_tokens"], 0);

    drop(stdin);
    let status = child.wait().expect("wait for forthix mcp");
    assert!(status.success());

    let _ = fs::remove_dir_all(&root);
}
