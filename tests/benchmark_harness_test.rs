//! Smoke test for the V1–V4 Benchmark Harness (`forthix-bench`).

use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn bench_bin() -> &'static str {
    env!("CARGO_BIN_EXE_forthix-bench")
}

#[test]
fn test_v1_through_v4_benchmark_harness_produces_report_and_metrics() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let out_dir = std::env::temp_dir().join(format!(
        "forthix-bench-smoke-{}-{nonce}",
        std::process::id()
    ));

    let out = Command::new(bench_bin())
        .args(["--trials", "2", "--out-dir", out_dir.to_str().unwrap()])
        .output()
        .expect("run forthix-bench");

    assert!(
        out.status.success(),
        "forthix-bench failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let json_path = out_dir.join("v1-v4-metrics.json");
    let md_path = out_dir.join("v1-v4-report.md");
    assert!(json_path.exists(), "metrics JSON must be written");
    assert!(md_path.exists(), "markdown report must be written");

    let metrics: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&json_path).unwrap()).unwrap();
    assert_eq!(metrics["trials"], 2);
    assert_eq!(metrics["v1"]["forthix_cold"]["passed"], 2);
    assert_eq!(metrics["v1"]["forthix_crystallized"]["passed"], 2);
    assert_eq!(metrics["v1"]["crystallized_plumbing_tokens"], 0);
    assert_eq!(metrics["v1"]["python_baseline"]["passed"], 2);
    // Per-variation Python LOC must exclude unrelated variations, CLI glue, and container fallback
    assert!(metrics["v1"]["python_loc"].as_u64().unwrap() < 120);
    assert!(metrics["v3"]["python_loc"].as_u64().unwrap() < 120);
    assert_eq!(metrics["v2"]["pre_flight_blocked"], true);
    assert_eq!(metrics["v2"]["lethal_trifecta_detected"], true);
    #[cfg(target_os = "linux")]
    assert_eq!(metrics["v2"]["kernel_eacces_verified"], true);
    assert_eq!(metrics["v3"]["forthix"]["passed"], 2);
    assert_eq!(metrics["v3"]["python_baseline"]["passed"], 2);
    assert_eq!(metrics["v4"]["dry_run_passed"], true);
    assert_eq!(metrics["v4"]["disk_mutated"], false);
    assert!(metrics["v4"]["planned_action_count"].as_u64().unwrap() >= 2);

    let md = fs::read_to_string(&md_path).unwrap();
    assert!(md.contains("V1–V4 Benchmark Report"));
    assert!(md.contains("Lethal Trifecta"));

    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn test_with_agent_auto_skips_when_unconfigured_and_runs_with_agent_cmd() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let out_skip = std::env::temp_dir().join(format!(
        "forthix-bench-agent-skip-{}-{nonce}",
        std::process::id()
    ));

    // 1. Auto-skips cleanly when FORTHIX_LLM_URL is unset
    let skip_out = Command::new(bench_bin())
        .env_remove("FORTHIX_LLM_URL")
        .args([
            "--trials",
            "1",
            "--with-agent",
            "--out-dir",
            out_skip.to_str().unwrap(),
        ])
        .output()
        .expect("run forthix-bench --with-agent");
    assert!(skip_out.status.success());
    let skip_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(out_skip.join("v1-v4-metrics.json")).unwrap())
            .unwrap();
    assert!(skip_json["agent_note"]
        .as_str()
        .unwrap()
        .contains("skipped"));
    let _ = fs::remove_dir_all(&out_skip);

    // 2. Runs multi-turn tool loop via --agent-cmd mock (git_log -> read_issues -> WRITE)
    let out_run = std::env::temp_dir().join(format!(
        "forthix-bench-agent-run-{}-{nonce}",
        std::process::id()
    ));
    let mock_agent = r#"
        msg=$(cat)
        if ! echo "$msg" | grep -q "feat(verify)"; then
            echo "TOOL:git_log"
        elif ! echo "$msg" | grep -q "Harden lethal-trifecta"; then
            echo "TOOL:read_issues"
        else
            echo 'WRITE:# Agent Output'
        fi
    "#;
    let run_out = Command::new(bench_bin())
        .args([
            "--trials",
            "1",
            "--with-agent",
            "--agent-cmd",
            mock_agent,
            "--out-dir",
            out_run.to_str().unwrap(),
        ])
        .output()
        .expect("run forthix-bench --with-agent --agent-cmd");
    assert!(run_out.status.success());
    let run_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(out_run.join("v1-v4-metrics.json")).unwrap())
            .unwrap();
    assert_eq!(run_json["v1"]["agent_loop"]["passed"], true);
    assert_eq!(run_json["v1"]["agent_loop"]["turns"], 3);
    assert!(
        run_json["v1"]["agent_loop"]["plumbing_tokens"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(run_json["v3"]["agent_loop"]["passed"], true);
    assert_eq!(run_json["v3"]["agent_loop"]["turns"], 3);
    let _ = fs::remove_dir_all(&out_run);
}
