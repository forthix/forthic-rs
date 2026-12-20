//! Offline integration tests for the 10-task Forthic v1.0 Eval Suite (`forthix-eval`).
//!
//! 1. Verifies `--reference` mode passes 10/10 through compile -> verify -> execute.
//! 2. Verifies `--live --cmd` Pass@1 -> error-hint feedback -> Pass@2 recovery loop
//!    offline using a tiny deterministic shell mock.

use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn eval_bin() -> &'static str {
    env!("CARGO_BIN_EXE_forthix-eval")
}

#[test]
fn test_eval_suite_reference_passes_10_of_10() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let out_dir = std::env::temp_dir().join(format!(
        "forthix-eval-ref-{}-{nonce}",
        std::process::id()
    ));

    let out = Command::new(eval_bin())
        .args(["--reference", "--out-dir", out_dir.to_str().unwrap()])
        .output()
        .expect("run forthix-eval --reference");

    assert!(
        out.status.success(),
        "forthix-eval --reference failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(out_dir.join("eval-metrics.json")).unwrap())
            .unwrap();
    assert_eq!(json["mode"], "reference");
    assert_eq!(json["total"], 10);
    assert_eq!(json["pass_at_1"], 10);
    assert_eq!(json["pass_at_2"], 10);

    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn test_eval_suite_live_pass2_hint_recovery_loop() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let out_dir = std::env::temp_dir().join(format!(
        "forthix-eval-live-{}-{nonce}",
        std::process::id()
    ));

    // Deterministic mock model:
    // - On Attempt 1 for any task, intentionally emits legacy `LENGTH` (triggers CompileError + hint `use polymorphic 'COUNT'`).
    // - On Attempt 2 (when prompt contains "use polymorphic 'COUNT'"), emits valid v1.0 for task 04 (`14 DAYS AGO TYPE-OF "datetime" ==`).
    let mock_cmd = r#"
        input=$(cat)
        if echo "$input" | grep -q "use polymorphic 'COUNT'"; then
            echo '14 DAYS AGO TYPE-OF "datetime" =='
        else
            echo "[ 1 2 3 ] LENGTH"
        fi
    "#;

    let out = Command::new(eval_bin())
        .args([
            "--live",
            "--cmd",
            mock_cmd,
            "--out-dir",
            out_dir.to_str().unwrap(),
        ])
        .output()
        .expect("run forthix-eval --live");

    assert!(
        out.status.success(),
        "forthix-eval --live failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(out_dir.join("eval-metrics.json")).unwrap())
            .unwrap();
    assert_eq!(json["mode"], "live");
    assert_eq!(json["pass_at_1"], 0);
    assert_eq!(json["pass_at_2"], 1); // task 04 recovered on Pass@2 after receiving Forthic's legacy-word fix hint!
    assert_eq!(json["error_categories_attempt_1"]["CompileError"], 10);

    let _ = fs::remove_dir_all(&out_dir);
}
