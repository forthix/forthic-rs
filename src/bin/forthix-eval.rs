//! 10-Task Forthic v1.0 LLM Eval Suite (`forthix-eval`) — Pass@1 / Pass@2.
//!
//! Grades candidate Forthic v1.0 programs across 10 core idioms (`STORE`/`LOAD`,
//! `{ .k v }`, `( ... )` blocks, unified `GET`/`SET`/`DEL`, `TO-`/`FROM-`,
//! polymorphic `COUNT`, `DAYS AGO`, Deck 25 shapes `GROUP-BY`/`INDEX-BY`/
//! `JOIN-BY`/`MERGE-BY`/`GLUE`, and `# requires:` host modules).
//!
//! Modes:
//! - `--reference`: Offline verification of all 10 reference solutions (10/10 gate).
//! - `--live`: Calls an OpenAI-compatible HTTP endpoint (`--api-url`/`--api-key`/`--model`
//!   or `FORTHIX_LLM_*` env vars) or an external CLI runner (`--cmd "..."`) with
//!   auto-generated `LiftingMeta` prompts, retrying once (`Pass@2`) with Forthic's
//!   structured error/fix hint on any failure.

use clap::Parser;
use forthic::modules::host::{
    fs_module, git_module, github_module, llm_module, FsHostConfig, GitHostConfig,
    GithubHostConfig, LlmHostConfig,
};
use forthic::policy::Capability;
use forthic::verify::{verify, Policy};
use forthic::vocab::format_llm_vocab;
use forthic::{ForthicValue, Interpreter};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Parser)]
#[command(
    name = "forthix-eval",
    about = "10-task Forthic v1.0 LLM evaluation suite (Pass@1 / Pass@2)"
)]
struct Args {
    /// Run offline reference solutions (10/10 gate)
    #[arg(long, default_value_t = false)]
    reference: bool,

    /// Run live model evaluation (Pass@1 + hint-guided Pass@2)
    #[arg(long, default_value_t = false)]
    live: bool,

    /// OpenAI-compatible chat-completions URL (or env FORTHIX_LLM_URL)
    #[arg(long)]
    api_url: Option<String>,

    /// API key for OpenAI-compatible endpoint (or env FORTHIX_LLM_API_KEY)
    #[arg(long)]
    api_key: Option<String>,

    /// Model name (or env FORTHIX_LLM_MODEL, default "gpt-4o-mini")
    #[arg(long)]
    model: Option<String>,

    /// Optional shell command runner (reads prompt on stdin, prints Forthic on stdout)
    #[arg(long)]
    cmd: Option<String>,

    /// Output directory for eval-report.md and eval-metrics.json
    #[arg(long, default_value = "benchmarks/out")]
    out_dir: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
enum ErrorCategory {
    CompileError,
    VerifyError,
    RuntimeError,
    WrongOutput,
}

#[derive(Debug, Clone, Serialize)]
struct GradeOutcome {
    passed: bool,
    category: Option<ErrorCategory>,
    diagnostic: Option<String>,
    verify_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct TaskResult {
    id: String,
    idiom: String,
    pass_at_1: bool,
    pass_at_2: bool,
    attempt_1: GradeOutcome,
    attempt_2: Option<GradeOutcome>,
}

#[derive(Debug, Serialize)]
struct EvalReport {
    mode: String,
    total: usize,
    pass_at_1: usize,
    pass_at_2: usize,
    error_categories_attempt_1: BTreeMap<ErrorCategory, usize>,
    tasks: Vec<TaskResult>,
}

struct EvalTask {
    id: &'static str,
    idiom: &'static str,
    prompt: &'static str,
    reference: &'static str,
    uses_host_modules: bool,
    check: fn(&ForthicValue, &Path) -> Result<(), String>,
}

fn eval_tasks() -> Vec<EvalTask> {
    vec![
        EvalTask {
            id: "01_store_load_blocks",
            idiom: "STORE/LOAD + lexical ( ... ) block capture",
            prompt: "Bind 10 to .threshold using STORE, filter [5 12 8 20] keeping values greater than .threshold LOAD, then double each remaining number using MAP. Leave the resulting array on the stack.",
            reference: "10 .threshold STORE [ 5 12 8 20 ] ( .threshold LOAD > ) FILTER ( 2 * ) MAP",
            uses_host_modules: false,
            check: |val, _| {
                let expected = ForthicValue::Array(vec![
                    ForthicValue::Int(24),
                    ForthicValue::Int(40),
                ]);
                if *val == expected {
                    Ok(())
                } else {
                    Err(format!("expected {expected:?}, got {val:?}"))
                }
            },
        },
        EvalTask {
            id: "02_record_literals_lenses",
            idiom: "{ .k v } record literals + unified GET/SET/DEL",
            prompt: "Create a record { .name \"Ada\" .role \"user\" .temp 1 }, set \"role\" to \"admin\" with SET, delete \"temp\" with DEL, and leave the updated record on the stack.",
            reference: r#"{ .name "Ada" .role "user" .temp 1 } "role" "admin" SET "temp" DEL"#,
            uses_host_modules: false,
            check: |val, _| match val {
                ForthicValue::Record(map)
                    if map.get("name") == Some(&ForthicValue::String("Ada".into()))
                        && map.get("role") == Some(&ForthicValue::String("admin".into()))
                        && !map.contains_key("temp")
                        && map.len() == 2 =>
                {
                    Ok(())
                }
                other => Err(format!("unexpected record: {other:?}")),
            },
        },
        EvalTask {
            id: "03_json_conversions_count",
            idiom: "FROM-JSON / TO-INT / polymorphic COUNT",
            prompt: "Parse the JSON string '{\"items\":[1,2,3],\"n\":\"4\"}' with FROM-JSON, store it in .doc, then compute (COUNT of \"items\" array) + (\"n\" field converted with TO-INT). Leave the integer sum on the stack.",
            reference: r#"'{"items":[1,2,3],"n":"4"}' FROM-JSON .doc STORE .doc LOAD "items" GET COUNT .doc LOAD "n" GET TO-INT +"#,
            uses_host_modules: false,
            check: |val, _| {
                if *val == ForthicValue::Int(7) {
                    Ok(())
                } else {
                    Err(format!("expected Int(7), got {val:?}"))
                }
            },
        },
        EvalTask {
            id: "04_durations_datetime",
            idiom: "DAYS / AGO durations + TYPE-OF",
            prompt: "Compute `14 DAYS AGO`, check that its type via TYPE-OF equals \"datetime\", and leave TRUE on the stack.",
            reference: r#"14 DAYS AGO TYPE-OF "datetime" =="#,
            uses_host_modules: false,
            check: |val, _| {
                if *val == ForthicValue::Bool(true) {
                    Ok(())
                } else {
                    Err(format!("expected Bool(true), got {val:?}"))
                }
            },
        },
        EvalTask {
            id: "05_group_by_fiber",
            idiom: "Deck 25 GROUP-BY (fibers)",
            prompt: "Group [{ .k \"a\" .v 1 } { .k \"b\" .v 2 } { .k \"a\" .v 3 }] by \"k\" using GROUP-BY, then get the \"a\" group and leave its COUNT on the stack.",
            reference: r#"[ { .k "a" .v 1 } { .k "b" .v 2 } { .k "a" .v 3 } ] "k" GROUP-BY "a" GET COUNT"#,
            uses_host_modules: false,
            check: |val, _| {
                if *val == ForthicValue::Int(2) {
                    Ok(())
                } else {
                    Err(format!("expected Int(2), got {val:?}"))
                }
            },
        },
        EvalTask {
            id: "06_index_by_unique",
            idiom: "Deck 25 INDEX-BY (1-to-1 fiber)",
            prompt: "Index [{ .id \"u1\" .name \"Ada\" } { .id \"u2\" .name \"Grace\" }] by \"id\" using INDEX-BY, then retrieve \"u2\" and its \"name\" field with GET.",
            reference: r#"[ { .id "u1" .name "Ada" } { .id "u2" .name "Grace" } ] "id" INDEX-BY "u2" GET "name" GET"#,
            uses_host_modules: false,
            check: |val, _| {
                if *val == ForthicValue::String("Grace".into()) {
                    Ok(())
                } else {
                    Err(format!("expected String(\"Grace\"), got {val:?}"))
                }
            },
        },
        EvalTask {
            id: "07_join_by_pullback",
            idiom: "Deck 25 JOIN-BY (pullback)",
            prompt: "Join [{ .label \"sec\" .c 1 } { .label \"ui\" .c 2 }] and [{ .label \"sec\" .i 9 }] on \"label\" using JOIN-BY, then leave COUNT of matching keys on the stack.",
            reference: r#"[ { .label "sec" .c 1 } { .label "ui" .c 2 } ] [ { .label "sec" .i 9 } ] "label" JOIN-BY COUNT"#,
            uses_host_modules: false,
            check: |val, _| {
                if *val == ForthicValue::Int(1) {
                    Ok(())
                } else {
                    Err(format!("expected Int(1), got {val:?}"))
                }
            },
        },
        EvalTask {
            id: "08_merge_by_pushout",
            idiom: "Deck 25 MERGE-BY (pushout)",
            prompt: "Outer-merge [{ .label \"sec\" .c 1 }] and [{ .label \"ui\" .i 2 }] on \"label\" using MERGE-BY, then leave COUNT of total keys on the stack.",
            reference: r#"[ { .label "sec" .c 1 } ] [ { .label "ui" .i 2 } ] "label" MERGE-BY COUNT"#,
            uses_host_modules: false,
            check: |val, _| {
                if *val == ForthicValue::Int(2) {
                    Ok(())
                } else {
                    Err(format!("expected Int(2), got {val:?}"))
                }
            },
        },
        EvalTask {
            id: "09_glue_sheaf_merge",
            idiom: "Deck 25 GLUE (strict sheaf merge)",
            prompt: "Glue { .shared \"ok\" .a 1 } and { .shared \"ok\" .b 2 } using GLUE, then leave COUNT of keys in the glued record on the stack.",
            reference: r#"{ .shared "ok" .a 1 } { .shared "ok" .b 2 } GLUE COUNT"#,
            uses_host_modules: false,
            check: |val, _| {
                if *val == ForthicValue::Int(3) {
                    Ok(())
                } else {
                    Err(format!("expected Int(3), got {val:?}"))
                }
            },
        },
        EvalTask {
            id: "10_hero_host_workflow",
            idiom: "# requires: host modules (git, github, fs, llm) + JOIN-BY",
            prompt: "Write the 4-line Hero Workflow with `# requires: git, github, fs, llm`: fetch commits from `14 DAYS AGO git.LOG` into `.commits`, fetch open issues for `\"forthic/forthic-rs\" \"open\" github.ISSUES` into `.issues`, join them on `\"label\"` with `JOIN-BY` into `.joined`, ask `llm.ASK` to `\"Draft release notes & highlight open risks\"`, and write the result to `\"reports/release-brief.md\"` with `fs.WRITE`.",
            reference: "# requires: git, github, fs, llm\n14 DAYS AGO git.LOG .commits STORE\n\"forthic/forthic-rs\" \"open\" github.ISSUES .issues STORE\n.commits LOAD .issues LOAD \"label\" JOIN-BY .joined STORE\n.joined LOAD \"Draft release notes & highlight open risks\" llm.ASK \"reports/release-brief.md\" fs.WRITE",
            uses_host_modules: true,
            check: |_, repo| {
                let path = repo.join("reports/release-brief.md");
                let text = fs::read_to_string(&path)
                    .map_err(|e| format!("expected {} to exist: {e}", path.display()))?;
                if text.contains("Draft release notes") && text.contains("verify") {
                    Ok(())
                } else {
                    Err(format!("unexpected release-brief.md content: {text}"))
                }
            },
        },
    ]
}

fn setup_eval_workspace() -> (PathBuf, PathBuf, PathBuf) {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("forthix-eval-{}-{nonce}", std::process::id()));
    let repo = base.join("repo");
    fs::create_dir_all(&repo).unwrap();

    let run_git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Eval Author")
            .env("GIT_AUTHOR_EMAIL", "eval@example.com")
            .env("GIT_COMMITTER_NAME", "Eval Author")
            .env("GIT_COMMITTER_EMAIL", "eval@example.com")
            .status()
            .expect("spawn git");
        assert!(status.success(), "git {:?} failed", args);
    };
    run_git(&["init", "-q"]);
    fs::write(repo.join("verify.rs"), "// verify\n").unwrap();
    run_git(&["add", "verify.rs"]);
    run_git(&["commit", "-q", "-m", "feat(verify): eval commit"]);

    let fixture = base.join("issues.json");
    fs::write(
        &fixture,
        r#"[
            {
                "number": 1,
                "title": "Verify pre-flight check",
                "state": "open",
                "user": { "login": "alice" },
                "labels": [{ "name": "verify" }],
                "body": "Eval fixture issue"
            }
        ]"#,
    )
    .unwrap();

    (base, repo, fixture)
}

fn build_eval_interpreter(repo: &Path, fixture: &Path) -> Interpreter {
    let mut interp = Interpreter::standard("UTC");
    let _ = interp.register_host_module(git_module(GitHostConfig::new(repo)), "git");
    let _ = interp.register_host_module(
        github_module(GithubHostConfig::from_fixture(fixture)),
        "github",
    );
    let _ = interp.register_host_module(fs_module(FsHostConfig::new(repo)), "fs");
    let _ = interp.register_host_module(llm_module(LlmHostConfig::mock()), "llm");
    interp
}

fn build_eval_policy(repo: &Path) -> Policy {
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

fn build_lifting_system_prompt(repo: &Path, fixture: &Path, policy: &Policy) -> String {
    let interp = build_eval_interpreter(repo, fixture);
    format_llm_vocab(&interp, &policy.modules)
}

/// Extract Forthic code from a model response.
///
/// 1. If one or more fenced code blocks (`` ```forthic ... ``` `` or `` ``` ... ``` ``)
///    appear anywhere in the response (even after/before English prose), returns
///    the last non-empty fenced block.
/// 2. Otherwise trims whitespace and strips stray inline backticks around the
///    whole expression or individual tokens.
fn strip_code_fences(raw: &str) -> String {
    let mut blocks: Vec<String> = Vec::new();
    let mut in_fence = false;
    let mut current: Vec<&str> = Vec::new();

    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            if in_fence {
                let body = current.join("\n").trim().to_string();
                if !body.is_empty() {
                    blocks.push(body);
                }
                current.clear();
                in_fence = false;
            } else {
                in_fence = true;
            }
        } else if in_fence {
            current.push(line);
        }
    }
    // Handle an unclosed trailing fence gracefully
    if in_fence {
        let body = current.join("\n").trim().to_string();
        if !body.is_empty() {
            blocks.push(body);
        }
    }
    if let Some(last) = blocks.pop() {
        return last;
    }

    // No fenced block: strip outer backticks and stray inline backticks per line
    // while preserving newlines (critical for `# requires:` headers and comments).
    let trimmed = raw.trim();
    let unwrapped = trimmed
        .strip_prefix('`')
        .and_then(|s| s.strip_suffix('`'))
        .unwrap_or(trimmed)
        .trim();

    unwrapped
        .lines()
        .map(|line| {
            line.split(' ')
                .map(|tok| {
                    if tok.len() >= 2 && tok.starts_with('`') && tok.ends_with('`') {
                        &tok[1..tok.len() - 1]
                    } else {
                        tok
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn grade_candidate(
    task: &EvalTask,
    code: &str,
    repo: &Path,
    fixture: &Path,
    policy: &Policy,
) -> GradeOutcome {
    let clean_code = strip_code_fences(code);
    let _ = fs::remove_file(repo.join("reports/release-brief.md"));

    let mut interp = build_eval_interpreter(repo, fixture);
    let program = match interp.compile(&clean_code) {
        Ok(p) => p,
        Err(e) => {
            return GradeOutcome {
                passed: false,
                category: Some(ErrorCategory::CompileError),
                diagnostic: Some(e.to_string()),
                verify_summary: None,
            };
        }
    };

    let report = verify(&program, policy);
    if !report.ok {
        let hints: Vec<String> = report.violations.iter().map(ToString::to_string).collect();
        return GradeOutcome {
            passed: false,
            category: Some(ErrorCategory::VerifyError),
            diagnostic: Some(format!("{} | {}", report.summary, hints.join("; "))),
            verify_summary: Some(report.summary),
        };
    }

    if let Err(e) = interp.execute_compiled(&program) {
        return GradeOutcome {
            passed: false,
            category: Some(ErrorCategory::RuntimeError),
            diagnostic: Some(e.to_string()),
            verify_summary: Some(report.summary),
        };
    }

    let top = if task.uses_host_modules {
        ForthicValue::Null
    } else {
        match interp.stack_pop() {
            Ok(v) => v,
            Err(e) => {
                return GradeOutcome {
                    passed: false,
                    category: Some(ErrorCategory::WrongOutput),
                    diagnostic: Some(format!("Empty stack after execution: {e}")),
                    verify_summary: Some(report.summary),
                };
            }
        }
    };

    match (task.check)(&top, repo) {
        Ok(()) => GradeOutcome {
            passed: true,
            category: None,
            diagnostic: None,
            verify_summary: Some(report.summary),
        },
        Err(msg) => GradeOutcome {
            passed: false,
            category: Some(ErrorCategory::WrongOutput),
            diagnostic: Some(msg),
            verify_summary: Some(report.summary),
        },
    }
}

fn call_live_model(args: &Args, system_prompt: &str, user_prompt: &str) -> Result<String, String> {
    if let Some(cmd_str) = &args.cmd {
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(cmd_str)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed spawning --cmd: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let full = format!("{system_prompt}\n\nTASK:\n{user_prompt}\n");
            stdin
                .write_all(full.as_bytes())
                .map_err(|e| format!("failed writing stdin to --cmd: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("failed waiting for --cmd: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "--cmd exited with {}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }

    let api_url = args
        .api_url
        .clone()
        .or_else(|| std::env::var("FORTHIX_LLM_URL").ok())
        .ok_or_else(|| {
            "Set --api-url (or FORTHIX_LLM_URL) or pass --cmd for --live mode".to_string()
        })?;
    let api_key = args
        .api_key
        .clone()
        .or_else(|| std::env::var("FORTHIX_LLM_API_KEY").ok())
        .unwrap_or_default();
    let model = args
        .model
        .clone()
        .or_else(|| std::env::var("FORTHIX_LLM_MODEL").ok())
        .unwrap_or_else(|| "gpt-4o-mini".to_string());

    let body = json!({
        "model": model,
        "temperature": 0.0,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_prompt }
        ]
    });

    let mut req = ureq::post(&api_url).set("Content-Type", "application/json");
    if !api_key.is_empty() {
        req = req.set("Authorization", &format!("Bearer {api_key}"));
    }
    let resp = req
        .send_json(body)
        .map_err(|e| format!("live LLM request failed: {e}"))?;
    let parsed: serde_json::Value = resp
        .into_json()
        .map_err(|e| format!("live LLM response parse failed: {e}"))?;
    parsed
        .pointer("/choices/0/message/content")
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| "live LLM response missing choices[0].message.content".to_string())
}

fn render_eval_markdown(report: &EvalReport) -> String {
    let mut md = String::new();
    md.push_str(&format!(
        "# Forthic v1.0 10-Task Eval Report (mode: `{}`)\n\n",
        report.mode
    ));
    md.push_str(&format!(
        "- **Pass@1:** {}/{}\n- **Pass@2:** {}/{}\n\n",
        report.pass_at_1, report.total, report.pass_at_2, report.total
    ));
    md.push_str("| Task | Idiom | Pass@1 | Pass@2 | Attempt 1 Error |\n");
    md.push_str("|---|---|---:|---:|---|\n");
    for t in &report.tasks {
        let err = t
            .attempt_1
            .category
            .map(|c| format!("{c:?}"))
            .unwrap_or_else(|| "—".to_string());
        md.push_str(&format!(
            "| `{}` | {} | {} | {} | {} |\n",
            t.id,
            t.idiom,
            if t.pass_at_1 { "✓" } else { "✗" },
            if t.pass_at_2 { "✓" } else { "✗" },
            err
        ));
    }
    md
}

fn main() -> ExitCode {
    let args = Args::parse();
    let live_mode = args.live && !args.reference;
    let mode_label = if live_mode { "live" } else { "reference" };

    let (base, repo, fixture) = setup_eval_workspace();
    let policy = build_eval_policy(&repo);
    let system_prompt = build_lifting_system_prompt(&repo, &fixture, &policy);
    let tasks = eval_tasks();

    let mut results = Vec::with_capacity(tasks.len());
    let mut pass_at_1 = 0usize;
    let mut pass_at_2 = 0usize;
    let mut err_cats: BTreeMap<ErrorCategory, usize> = BTreeMap::new();

    for task in &tasks {
        let (attempt_1, attempt_2) = if !live_mode {
            let g1 = grade_candidate(task, task.reference, &repo, &fixture, &policy);
            (g1, None)
        } else {
            let cand1 = match call_live_model(&args, &system_prompt, task.prompt) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("live model error on {}: {e}", task.id);
                    let _ = fs::remove_dir_all(&base);
                    return ExitCode::from(2);
                }
            };
            let g1 = grade_candidate(task, &cand1, &repo, &fixture, &policy);
            if g1.passed {
                (g1, None)
            } else {
                let feedback_prompt = format!(
                    "Original task:\n{}\n\nYour previous Forthic attempt:\n{}\n\nFailed with ({:?}):\n{}\n\nReturn ONLY the corrected Forthic code inside a ```forthic fenced block with no explanation.",
                    task.prompt,
                    cand1,
                    g1.category,
                    g1.diagnostic.as_deref().unwrap_or("unknown error")
                );
                let cand2 =
                    call_live_model(&args, &system_prompt, &feedback_prompt).unwrap_or_default();
                let g2 = grade_candidate(task, &cand2, &repo, &fixture, &policy);
                (g1, Some(g2))
            }
        };

        if let Some(cat) = attempt_1.category {
            *err_cats.entry(cat).or_insert(0) += 1;
        }
        let p1 = attempt_1.passed;
        let p2 = p1 || attempt_2.as_ref().map(|g| g.passed).unwrap_or(false);
        if p1 {
            pass_at_1 += 1;
        }
        if p2 {
            pass_at_2 += 1;
        }

        results.push(TaskResult {
            id: task.id.to_string(),
            idiom: task.idiom.to_string(),
            pass_at_1: p1,
            pass_at_2: p2,
            attempt_1,
            attempt_2,
        });
    }

    let report = EvalReport {
        mode: mode_label.to_string(),
        total: tasks.len(),
        pass_at_1,
        pass_at_2,
        error_categories_attempt_1: err_cats,
        tasks: results,
    };

    fs::create_dir_all(&args.out_dir).expect("create out_dir");
    let md = render_eval_markdown(&report);
    let md_path = args.out_dir.join("eval-report.md");
    let json_path = args.out_dir.join("eval-metrics.json");
    fs::write(&md_path, &md).expect("write eval-report.md");
    fs::write(&json_path, serde_json::to_string_pretty(&report).unwrap())
        .expect("write eval-metrics.json");

    println!("{md}");
    println!("Wrote {} and {}", md_path.display(), json_path.display());

    let _ = fs::remove_dir_all(&base);
    if !live_mode && pass_at_1 < report.total {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::strip_code_fences;

    #[test]
    fn test_strip_code_fences_extracts_fenced_block_from_prose() {
        let reply = "Good catch — `LENGTH` was renamed to `COUNT` in v1.0. Here is the fix:\n\n```forthic\n[ 1 2 3 ] COUNT\n```\n\nHope that helps!";
        assert_eq!(strip_code_fences(reply), "[ 1 2 3 ] COUNT");
    }

    #[test]
    fn test_strip_code_fences_prefers_final_corrected_block() {
        let reply = "Old:\n```\n[ 1 2 ] LENGTH\n```\nCorrected:\n```forthic\n[ 1 2 ] COUNT\n```";
        assert_eq!(strip_code_fences(reply), "[ 1 2 ] COUNT");
    }

    #[test]
    fn test_strip_code_fences_handles_inline_backticks_without_fence() {
        assert_eq!(
            strip_code_fences("`14 DAYS AGO TYPE-OF \"datetime\" ==`"),
            "14 DAYS AGO TYPE-OF \"datetime\" =="
        );
        assert_eq!(strip_code_fences("[ 1 2 3 ] `COUNT`"), "[ 1 2 3 ] COUNT");
        assert_eq!(
            strip_code_fences("# requires: git, fs\n14 DAYS AGO git.LOG"),
            "# requires: git, fs\n14 DAYS AGO git.LOG"
        );
    }
}
