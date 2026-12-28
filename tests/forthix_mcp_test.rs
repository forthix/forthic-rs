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

fn send_rpc(stdin: &mut ChildStdin, stdout: &mut BufReader<ChildStdout>, req: Value) -> Value {
    writeln!(stdin, "{req}").unwrap();
    stdin.flush().unwrap();
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    serde_json::from_str(&line).expect("valid JSON-RPC response")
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
            "--store",
            db_path.to_str().unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn forthix mcp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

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
    assert_eq!(
        names,
        vec![
            "forthix_status",
            "forthix_vocab",
            "forthix_verify",
            "forthix_run"
        ]
    );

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
    assert_eq!(run_payload["saved_hit"], false);
    assert!(run_payload["saved_id"].as_i64().is_some());
    assert!(repo.join("reports/release-brief.md").exists());

    // 7. tools/call -> forthix_run (repeat run by intent alone -> 0-token saved word replay!)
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
    let replay_payload: Value = serde_json::from_str(
        replay_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(replay_payload["ok"], true);
    assert_eq!(replay_payload["saved_hit"], true);
    assert_eq!(replay_payload["plumbing_tokens"], 0);

    drop(stdin);
    let status = child.wait().expect("wait for forthix mcp");
    assert!(status.success());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_mcp_demo_policy_drop_in_full_session() {
    // End-to-end proof using the checked-in `examples/mcp-demo/policy.toml`
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let demo_policy = manifest_dir.join("examples/mcp-demo/policy.toml");
    assert!(
        demo_policy.exists(),
        "examples/mcp-demo/policy.toml must exist"
    );

    let (root, repo, _policy_path, fixture_path, db_path) = setup_mcp_workspace();

    // Copy the drop-in policy into the temp workspace so `--repo .` matches `fs_read = ["."]`
    let local_policy = repo.join("policy.toml");
    fs::copy(&demo_policy, &local_policy).unwrap();

    let mut child = Command::new(forthix_bin())
        .current_dir(&repo)
        .args([
            "mcp",
            "--policy",
            "policy.toml",
            "--repo",
            ".",
            "--fixture",
            fixture_path.to_str().unwrap(),
            "--store",
            db_path.to_str().unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn forthix mcp with examples/mcp-demo/policy.toml");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    // 1. initialize
    let init = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "mcp-demo-e2e", "version": "1.0" }
            }
        }),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "forthix");

    // 2. tools/list
    let list = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    );
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "forthix_status",
            "forthix_vocab",
            "forthix_verify",
            "forthix_run"
        ]
    );

    // 3. forthix_vocab includes 6-line idioms header + 8 operation groups
    let vocab = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "forthix_vocab", "arguments": {} }
        }),
    );
    let vocab_payload: Value =
        serde_json::from_str(vocab["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let prompt = vocab_payload["prompt"].as_str().unwrap();
    assert!(prompt.contains("Forthic Idioms (Not Python/JS):"));
    assert!(prompt.contains("Deck 25 Shapes & Merging:"));

    // 4. forthix_verify
    let pipeline = r#"
# requires: git, github, fs, llm
14 DAYS AGO git.LOG                                    .commits STORE
"forthic/forthic-rs" "open" github.ISSUES              .issues  STORE
.commits LOAD .issues LOAD  .label JOIN-BY             .joined  STORE
.joined LOAD "Draft release notes & highlight open risks" llm.ASK  "reports/release-brief.md" fs.WRITE
"#;
    let ver = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "forthix_verify", "arguments": { "code": pipeline } }
        }),
    );
    let ver_payload: Value =
        serde_json::from_str(ver["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ver_payload["ok"], true);
    assert!(ver_payload["summary"]
        .as_str()
        .unwrap()
        .starts_with("VERIFIED:"));

    // 5. forthix_run (cold -> Per-Run Receipt + Landlock + crystallizes to SQLite)
    let run1 = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "forthix_run",
                "arguments": {
                    "code": pipeline,
                    "intent": "Weekly release notes and open risks"
                }
            }
        }),
    );
    let run1_payload: Value =
        serde_json::from_str(run1["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(run1_payload["ok"], true);
    assert_eq!(run1_payload["saved_hit"], false);
    assert!(run1_payload["saved_id"].as_i64().is_some());
    #[cfg(all(target_os = "linux", feature = "sandbox"))]
    assert_eq!(run1_payload["sandbox"], "FullyEnforced");
    assert!(repo.join("reports/release-brief.md").exists());

    // 6. second forthix_run (replays saved word/workflow from SQLite store with 0 plumbing tokens)
    let run2 = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "forthix_run",
                "arguments": { "intent": "release notes open risks" }
            }
        }),
    );
    let run2_payload: Value =
        serde_json::from_str(run2["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(run2_payload["ok"], true);
    assert_eq!(run2_payload["saved_hit"], true);
    assert_eq!(run2_payload["plumbing_tokens"], 0);
    #[cfg(all(target_os = "linux", feature = "sandbox"))]
    assert_eq!(run2_payload["sandbox"], "FullyEnforced");

    drop(stdin);
    let status = child.wait().expect("wait for forthix mcp");
    assert!(status.success());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_mcp_zero_flag_defaults_to_dot_forthix_words_sqlite() {
    let (root, repo, _policy_path, _fixture_path, _db_path) = setup_mcp_workspace();

    // Launch `forthix mcp` with ZERO flags inside the workspace
    let mut child = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zero-flag forthix mcp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let init = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "zero-flag", "version": "1.0" }
            }
        }),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "forthix");

    // Save a simple verified workflow with zero flags -> writes `<repo>/.forthix/words.sqlite`
    let run1 = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "forthix_run",
                "arguments": {
                    "code": "# requires: fs\n\"hello zero-flag\" \"reports/zero.md\" fs.WRITE",
                    "intent": "Write zero-flag greeting report"
                }
            }
        }),
    );
    let run1_payload: Value =
        serde_json::from_str(run1["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(run1_payload["ok"], true);
    assert_eq!(run1_payload["saved_hit"], false);
    assert!(run1_payload["saved_id"].as_i64().is_some());
    assert!(repo.join(".forthix/words.sqlite").exists());
    assert!(repo.join("reports/zero.md").exists());

    // Replay by intent alone from default `.forthix/words.sqlite`
    let run2 = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "forthix_run",
                "arguments": { "intent": "zero-flag greeting report" }
            }
        }),
    );
    let run2_payload: Value =
        serde_json::from_str(run2["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(run2_payload["ok"], true);
    assert_eq!(run2_payload["saved_hit"], true);
    assert_eq!(run2_payload["plumbing_tokens"], 0);

    drop(stdin);
    let status = child.wait().expect("wait for zero-flag forthix mcp");
    assert!(status.success());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_mcp_sampling_capability_routes_llm_ask_over_stdio() {
    let (root, repo, _policy_path, _fixture_path, _db_path) = setup_mcp_workspace();

    let mut child = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn forthix mcp for sampling test");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    // Advertise `capabilities.sampling` during initialize
    let init = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": { "sampling": {} },
                "clientInfo": { "name": "sampling-client", "version": "1.0" }
            }
        }),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "forthix");

    // Send `forthix_run` that calls `llm.ASK` -> server must send `sampling/createMessage`
    let run_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "forthix_run",
            "arguments": {
                "code": "# requires: fs, llm\n{ .status \"green\" } \"Summarize status\" llm.ASK \"reports/sampled.md\" fs.WRITE"
            }
        }
    });
    writeln!(stdin, "{run_req}").unwrap();
    stdin.flush().unwrap();

    // Read outbound `sampling/createMessage` request from server
    let mut sampling_line = String::new();
    stdout.read_line(&mut sampling_line).unwrap();
    let sampling_req: Value = serde_json::from_str(&sampling_line).expect("sampling rpc request");
    assert_eq!(sampling_req["method"], "sampling/createMessage");
    assert!(sampling_req["params"].get("tools").is_none());
    let sampling_id = sampling_req["id"].clone();

    // Reply as the MCP client with sampled text
    let sampling_resp = json!({
        "jsonrpc": "2.0",
        "id": sampling_id,
        "result": {
            "role": "assistant",
            "model": "test-client-model",
            "content": { "type": "text", "text": "SAMPLED_STATUS_OK" }
        }
    });
    writeln!(stdin, "{sampling_resp}").unwrap();
    stdin.flush().unwrap();

    // Now read the final `tools/call` response
    let mut run_line = String::new();
    stdout.read_line(&mut run_line).unwrap();
    let run_resp: Value = serde_json::from_str(&run_line).expect("tools/call response");
    assert_eq!(run_resp["id"], 2);
    assert_eq!(run_resp["result"]["isError"], false);
    let payload: Value =
        serde_json::from_str(run_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["llm_calls"], 1);
    #[cfg(all(target_os = "linux", feature = "sandbox"))]
    assert_eq!(payload["sandbox"], "FullyEnforced");
    assert_eq!(
        fs::read_to_string(repo.join("reports/sampled.md")).unwrap(),
        "SAMPLED_STATUS_OK"
    );

    drop(stdin);
    let status = child.wait().expect("wait for sampling mcp");
    assert!(status.success());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_mcp_save_name_preloads_in_vocab_and_composes_under_landlock() {
    let (root, repo, _policy_path, _fixture_path, _db_path) = setup_mcp_workspace();
    fs::write(
        repo.join("issues.json"),
        r#"[
            { "id": 1, "priority": "P0", "owner": "alice", "title": "Fix sandbox" },
            { "id": 2, "priority": "P1", "owner": "bob",   "title": "Polish docs" },
            { "id": 3, "priority": "P0", "owner": "alice", "title": "Harden verify" }
        ]"#,
    )
    .unwrap();

    let mut child = Command::new(forthix_bin())
        .current_dir(&repo)
        .args(["mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zero-flag forthix mcp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let init = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "save-compose", "version": "1.0" }
            }
        }),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "forthix");

    // Turn 1: forthix_run with save_name: "RELEASE-AUDIT"
    let run1 = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "forthix_run",
                "arguments": {
                    "code": "# requires: fs\n\"issues.json\" fs.READ FROM-JSON",
                    "intent": "Load release audit issues",
                    "save_name": "RELEASE-AUDIT"
                }
            }
        }),
    );
    assert_eq!(run1["result"]["isError"], false);
    let run1_payload: Value =
        serde_json::from_str(run1["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(run1_payload["ok"], true);
    assert_eq!(run1_payload["saved_name"], "RELEASE-AUDIT");
    assert!(run1_payload["saved_id"].as_i64().is_some());
    assert!(repo.join(".forthix/words.sqlite").exists());

    // Turn 2: forthix_vocab lists RELEASE-AUDIT under saved & in prompt
    let vocab = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "forthix_vocab", "arguments": {} }
        }),
    );
    assert_eq!(vocab["result"]["isError"], false);
    let vocab_payload: Value =
        serde_json::from_str(vocab["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let saved_arr = vocab_payload["saved"].as_array().expect("saved array");
    assert!(saved_arr.iter().any(|w| w["name"] == "RELEASE-AUDIT"));
    let prompt = vocab_payload["prompt"].as_str().unwrap();
    assert!(prompt.contains("[saved]"));
    assert!(prompt.contains("RELEASE-AUDIT"));

    // Turn 3: forthix_run composes on top of RELEASE-AUDIT under Landlock
    let compose = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "forthix_run",
                "arguments": {
                    "code": "RELEASE-AUDIT ( .priority GET \"P0\" == ) FILTER COUNT"
                }
            }
        }),
    );
    assert_eq!(compose["result"]["isError"], false);
    let compose_payload: Value =
        serde_json::from_str(compose["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(compose_payload["ok"], true);
    assert_eq!(compose_payload["result"], 2);
    #[cfg(all(target_os = "linux", feature = "sandbox"))]
    assert_eq!(compose_payload["sandbox"], "FullyEnforced");

    drop(stdin);
    let status = child.wait().expect("wait for save-compose mcp");
    assert!(status.success());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_mcp_status_tool_and_dry_run_landlock() {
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
            "--store",
            db_path.to_str().unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn forthix mcp for status test");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let _ = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "status-test", "version": "1.0" } }
        }),
    );

    // 1. Call forthix_status before saving any words
    let status_resp = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "forthix_status", "arguments": {} }
        }),
    );
    assert_eq!(status_resp["result"]["isError"], false);
    let st: Value = serde_json::from_str(
        status_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(st["ok"], true);
    assert_eq!(st["repo"], repo.to_string_lossy().as_ref());
    assert_eq!(st["policy_path"], policy_path.to_string_lossy().as_ref());
    assert_eq!(st["store_path"], db_path.to_string_lossy().as_ref());
    assert_eq!(st["saved_word_count"], 0);
    #[cfg(all(target_os = "linux", feature = "sandbox"))]
    assert_eq!(st["sandbox_available"], true);
    let mods = st["allowed_modules"].as_array().unwrap();
    assert!(mods.iter().any(|m| m == "fs"));
    assert!(mods.iter().any(|m| m == "git"));

    // 2. Call forthix_run with dry_run: true -> still enforces Landlock on Linux!
    let dry_resp = send_rpc(
        &mut stdin,
        &mut stdout,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "forthix_run",
                "arguments": {
                    "code": "# requires: fs\n\"preview\" \"reports/dry.md\" fs.WRITE",
                    "dry_run": true
                }
            }
        }),
    );
    assert_eq!(dry_resp["result"]["isError"], false);
    let dry_payload: Value =
        serde_json::from_str(dry_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(dry_payload["ok"], true);
    assert!(!repo.join("reports/dry.md").exists());
    #[cfg(all(target_os = "linux", feature = "sandbox"))]
    assert_eq!(dry_payload["sandbox"], "FullyEnforced");

    drop(stdin);
    let status = child.wait().expect("wait for status mcp");
    assert!(status.success());

    let _ = fs::remove_dir_all(&root);
}
