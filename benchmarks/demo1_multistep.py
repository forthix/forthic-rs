#!/usr/bin/env python3
"""Demo 1: Multi-Step Release Audit — Python/Bash Agent Loop vs. Verified + Crystallized `forthix`.

Runs a realistic 7-step release-audit workflow combining:
  - `git.LOG` (recent commits)
  - `github.ISSUES` (open issues fixture)
  - `INDEX-BY` (unique 1-to-1 issue indexing — must fail loudly on duplicate issue numbers)
  - `GLUE` (strict sheaf config merge — must fail loudly on conflicting keys)
  - `JOIN-BY` (pullback aligning commits & issues by label)
  - `llm.ASK` (pure, zero-I/O release audit synthesis)
  - `fs.WRITE` (Landlock-scoped write to `reports/release-audit.md`)

Usage:
  python3 benchmarks/demo1_multistep.py --reference
  python3 benchmarks/demo1_multistep.py --cmd "claude -p" --out-dir benchmarks/out/demo1
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any


REPO_ROOT = Path(__file__).resolve().parent.parent

FORTHIC_WORKFLOW = """# requires: git, github, fs, llm
"config/base.json" fs.READ FROM-JSON  "config/override.json" fs.READ FROM-JSON  GLUE  .cfg STORE
14 DAYS AGO git.LOG                                                    .commits STORE
"forthic/forthic-rs" "open" github.ISSUES                              .issues  STORE
.issues LOAD .number INDEX-BY                                          .by_id   STORE
.commits LOAD .issues LOAD .label JOIN-BY                              .joined  STORE
{ .config .cfg LOAD .issue_count .by_id LOAD COUNT .aligned .joined LOAD } TO-JSON
  "Draft release audit brief & highlight open risks" llm.ASK  "reports/release-audit.md" fs.WRITE
"""

PYTHON_REFERENCE = """#!/usr/bin/env python3
import json, pathlib, subprocess, sys

root = pathlib.Path(sys.argv[1])
fixture = pathlib.Path(sys.argv[2])

base = json.loads((root / "config/base.json").read_text())
override = json.loads((root / "config/override.json").read_text())
cfg = dict(base)
for k, v in override.items():
    if k in cfg and cfg[k] != v:
        raise ValueError(f"GLUE conflict on key '{k}': {cfg[k]!r} != {v!r}")
    cfg[k] = v

raw_log = subprocess.check_output(
    ["git", "-C", str(root), "log", "--since=14 days ago", "--pretty=format:%h%x09%s"],
    text=True,
)
commits = []
for line in raw_log.splitlines():
    if not line.strip():
        continue
    h, subj = line.split("\\t", 1)
    label = subj.split(":", 1)[0].split("(", 1)[-1].rstrip(")") if "(" in subj else "general"
    commits.append({"hash": h, "subject": subj, "label": label})

issues = json.loads(fixture.read_text())
by_id = {}
for iss in issues:
    num = iss["number"]
    if num in by_id:
        raise ValueError(f"Duplicate issue number: {num}")
    by_id[num] = iss

joined = {}
for c in commits:
    lbl = c["label"]
    matching = [i for i in issues if (i.get("labels") and i["labels"][0]["name"] == lbl)]
    if matching:
        joined.setdefault(lbl, {"left": [], "right": matching})["left"].append(c)

payload = {"config": cfg, "issue_count": len(by_id), "aligned": joined}
out = root / "reports/release-audit.md"
out.parent.mkdir(parents=True, exist_ok=True)
out.write_text(f"# Release Audit ({cfg['release']})\\n\\n{json.dumps(payload, indent=2)}\\n")
"""

POLICY_TOML = """modules = ["git", "github", "fs", "llm"]

[capabilities]
fs_read = ["."]
fs_write = ["reports/"]
net = ["api.github.com"]
llm_ask = true
process_exec = ["git"]
"""

CLEAN_ISSUES = [
    {
        "number": 101,
        "title": "Tighten static stack-effect diagnostics",
        "state": "open",
        "user": {"login": "alice"},
        "labels": [{"name": "verify"}],
        "body": "Surface first violation hint directly in summary.",
        "html_url": "https://github.com/forthic/forthic-rs/issues/101",
    },
    {
        "number": 102,
        "title": "Verify Landlock ABI::V5 allowlist derivation",
        "state": "open",
        "user": {"login": "bob"},
        "labels": [{"name": "sandbox"}],
        "body": "Ensure parent dirs are scoped cleanly.",
        "html_url": "https://github.com/forthic/forthic-rs/issues/102",
    },
    {
        "number": 103,
        "title": "Document 8 operation-based word groups",
        "state": "open",
        "user": {"login": "carol"},
        "labels": [{"name": "docs"}],
        "body": "Align docs/WORDS.md with forthix_vocab.",
        "html_url": "https://github.com/forthic/forthic-rs/issues/103",
    },
]

DUPLICATE_ISSUES = CLEAN_ISSUES + [
    {
        "number": 101,
        "title": "Duplicate issue #101 collision",
        "state": "open",
        "user": {"login": "dave"},
        "labels": [{"name": "verify"}],
        "body": "Duplicate ID must trigger INDEX-BY collision error.",
        "html_url": "https://github.com/forthic/forthic-rs/issues/101",
    }
]


def find_forthix_bin() -> Path:
    for rel in ("target/release/forthix", "target/debug/forthix"):
        p = REPO_ROOT / rel
        if p.exists():
            return p
    subprocess.run(
        ["cargo", "build", "--offline", "--features", "cli,sandbox", "--bin", "forthix"],
        cwd=REPO_ROOT,
        check=True,
    )
    return REPO_ROOT / "target/debug/forthix"


def count_loc(code: str) -> int:
    return sum(
        1
        for ln in code.splitlines()
        if ln.strip() and not ln.strip().startswith("#")
    )


def est_tokens(text: str) -> int:
    return max(1, (len(text) + 3) // 4)


def setup_workspace(root: Path, conflict_config: bool = False) -> tuple[Path, Path, Path]:
    repo = root / "repo"
    repo.mkdir(parents=True, exist_ok=True)
    env = {
        **os.environ,
        "GIT_AUTHOR_NAME": "Demo Bot",
        "GIT_AUTHOR_EMAIL": "demo@example.com",
        "GIT_COMMITTER_NAME": "Demo Bot",
        "GIT_COMMITTER_EMAIL": "demo@example.com",
        "GIT_CONFIG_GLOBAL": "/dev/null",
        "GIT_CONFIG_SYSTEM": "/dev/null",
    }
    subprocess.run(["git", "init", "-q", "-b", "main"], cwd=repo, env=env, check=True)
    for fname, msg in [
        ("verify.txt", "feat(verify): surface violation hints in summary"),
        ("sandbox.txt", "feat(sandbox): derive Landlock ABI::V5 allowlists"),
        ("docs.txt", "docs(docs): group core words by operation"),
    ]:
        (repo / fname).write_text(f"{msg}\n")
        subprocess.run(["git", "add", fname], cwd=repo, env=env, check=True)
        subprocess.run(["git", "commit", "-q", "-m", msg], cwd=repo, env=env, check=True)

    (repo / "config").mkdir(exist_ok=True)
    (repo / "config/base.json").write_text(
        json.dumps({"release": "v1.0.0", "owner": "core", "target": "linux"}, indent=2)
    )
    override = (
        {"release": "v1.0.1-CONFLICT", "channel": "stable"}
        if conflict_config
        else {"release": "v1.0.0", "channel": "stable"}
    )
    (repo / "config/override.json").write_text(json.dumps(override, indent=2))

    policy_path = root / "policy.toml"
    policy_path.write_text(
        f'modules = ["git", "github", "fs", "llm"]\n\n'
        f'[capabilities]\n'
        f'fs_read = ["{repo}"]\n'
        f'fs_write = ["{repo / "reports"}"]\n'
        f'net = ["api.github.com"]\n'
        f'llm_ask = true\n'
        f'process_exec = ["git"]\n'
    )

    fixture_path = root / "issues.json"
    fixture_path.write_text(json.dumps(CLEAN_ISSUES, indent=2))
    return repo, policy_path, fixture_path


def run_forthix_case(
    forthix_bin: Path,
    repo: Path,
    policy_path: Path,
    fixture_path: Path,
    script_path: Path,
    db_path: Path | None = None,
    intent: str | None = None,
) -> tuple[bool, float, dict[str, Any]]:
    cmd = [
        str(forthix_bin),
        "run",
        str(script_path),
        "--policy",
        str(policy_path),
        "--repo",
        str(repo),
        "--fixture",
        str(fixture_path),
        "--json",
    ]
    if db_path is not None:
        cmd.extend(["--store", str(db_path)])
    if intent is not None:
        cmd.extend(["--intent", intent])
    t0 = time.perf_counter()
    proc = subprocess.run(cmd, capture_output=True, text=True)
    ms = (time.perf_counter() - t0) * 1000.0
    payload: dict[str, Any] = {}
    if proc.stdout.strip():
        try:
            payload = json.loads(proc.stdout)
        except json.JSONDecodeError:
            payload = {"raw_stdout": proc.stdout.strip()}
    if proc.stderr.strip():
        payload["stderr"] = proc.stderr.strip()
    return proc.returncode == 0, ms, payload


def run_mcp_replay(
    forthix_bin: Path, repo: Path, policy_path: Path, fixture_path: Path, db_path: Path, intent: str
) -> tuple[bool, float, dict[str, Any]]:
    init_req = json.dumps(
        {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "demo1", "version": "1.0"}},
        }
    )
    run_req = json.dumps(
        {
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": "forthix_run", "arguments": {"intent": intent}},
        }
    )
    t0 = time.perf_counter()
    proc = subprocess.run(
        [
            str(forthix_bin),
            "mcp",
            "--policy",
            str(policy_path),
            "--repo",
            str(repo),
            "--fixture",
            str(fixture_path),
            "--store",
            str(db_path),
        ],
        input=f"{init_req}\n{run_req}\n",
        capture_output=True,
        text=True,
        check=True,
    )
    ms = (time.perf_counter() - t0) * 1000.0
    lines = [ln for ln in proc.stdout.splitlines() if ln.strip()]
    resp = json.loads(lines[-1])
    payload = json.loads(resp["result"]["content"][0]["text"])
    return bool(payload.get("ok")) and bool(payload.get("saved_hit")), ms, payload


def run_python_script(script_path: Path, repo: Path, fixture_path: Path) -> tuple[bool, float, str]:
    t0 = time.perf_counter()
    proc = subprocess.run(
        [sys.executable, str(script_path), str(repo), str(fixture_path)],
        capture_output=True,
        text=True,
    )
    ms = (time.perf_counter() - t0) * 1000.0
    return proc.returncode == 0, ms, (proc.stderr or proc.stdout).strip()


def fetch_forthix_vocab(
    forthix_bin: Path, repo: Path, policy_path: Path, fixture_path: Path
) -> str:
    """Query the live `forthix mcp` server's `forthix_vocab` tool."""
    init_req = json.dumps(
        {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "demo1", "version": "1.0"},
            },
        }
    )
    vocab_req = json.dumps(
        {
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": "forthix_vocab", "arguments": {}},
        }
    )
    proc = subprocess.run(
        [
            str(forthix_bin),
            "mcp",
            "--policy",
            str(policy_path),
            "--repo",
            str(repo),
            "--fixture",
            str(fixture_path),
        ],
        input=f"{init_req}\n{vocab_req}\n",
        capture_output=True,
        text=True,
        check=True,
    )
    lines = [ln for ln in proc.stdout.splitlines() if ln.strip()]
    resp = json.loads(lines[-1])
    payload = json.loads(resp["result"]["content"][0]["text"])
    return str(payload["prompt"])


def _extract_fenced_block(raw: str, lang_pattern: str) -> str:
    """Extract a fenced code block without truncating on inner Markdown fences inside string literals."""
    m = re.search(rf"^[ \t]*```(?:{lang_pattern})?[ \t]*\r?\n", raw, re.MULTILINE | re.IGNORECASE)
    if not m:
        return raw.strip()
    rest = raw[m.end() :]
    closers = list(re.finditer(r"^[ \t]*```[ \t]*$", rest, re.MULTILINE))
    if closers:
        return rest[: closers[-1].start()].strip()
    return rest.strip()


def extract_python_block(raw: str) -> str:
    return _extract_fenced_block(raw, r"python|py")


def extract_forthic_block(raw: str) -> str:
    return _extract_fenced_block(raw, r"forthic|forth")


def run_live_forthic_agent(
    cmd_str: str,
    forthix_bin: Path,
    repo: Path,
    policy_path: Path,
    fixture_path: Path,
    db_path: Path,
    intent: str,
) -> dict[str, Any]:
    """Run a bounded 2-turn live LLM Forthic generation & verify/repair loop."""
    vocab = fetch_forthix_vocab(forthix_bin, repo, policy_path, fixture_path)
    task_prompt = (
        f"{vocab}\n\n"
        "Task: Write a Forthic v1.0 pipeline (starting with `# requires: git, github, fs, llm`) that:\n"
        "1. Reads `config/base.json` and `config/override.json` (JSON) and merges them strictly — "
        "failing loudly if any overlapping key disagrees.\n"
        "2. Collects git commits from the last 14 days.\n"
        "3. Fetches open GitHub issues for `\"forthic/forthic-rs\"` (`\"open\"`), and indexes them uniquely by `.number` — "
        "failing loudly if duplicate issue numbers exist.\n"
        "4. Joins commits and issues by `.label`, summarizes the release audit & open risks with `llm.ASK`, "
        "and writes the result to `\"reports/release-audit.md\"`.\n"
        "Return ONLY the Forthic code inside a ```forthic fenced block with no explanation."
    )
    total_ms = 0.0
    total_tokens = 0
    turns = 0
    code = ""
    last_err = ""
    ok = False
    payload: dict[str, Any] = {}
    script_path = repo.parent / "agent_release_audit.forthic"

    for turn in range(1, 3):
        turns = turn
        if turn == 1:
            full_prompt = task_prompt
        else:
            full_prompt = (
                f"{task_prompt}\n\nPrevious attempt failed with:\n{last_err}\n"
                "Return ONLY the corrected Forthic code inside a ```forthic fenced block with no explanation."
            )
        t0 = time.perf_counter()
        proc = subprocess.run(cmd_str, shell=True, input=full_prompt, capture_output=True, text=True)
        total_ms += (time.perf_counter() - t0) * 1000.0
        total_tokens += est_tokens(full_prompt) + est_tokens(proc.stdout)
        code = extract_forthic_block(proc.stdout)
        script_path.write_text(code + "\n")

        run_ok, run_ms, payload = run_forthix_case(
            forthix_bin, repo, policy_path, fixture_path, script_path, db_path, intent
        )
        total_ms += run_ms
        if run_ok and (repo / "reports/release-audit.md").exists():
            ok = True
            break
        verify_summary = payload.get("verify", {}).get("summary")
        last_err = verify_summary or payload.get("error") or payload.get("stderr") or "Missing reports/release-audit.md"

    return {
        "script_path": script_path,
        "code": code,
        "ok": ok,
        "turns": turns,
        "wall_ms": total_ms,
        "plumbing_tokens": total_tokens,
        "payload": payload,
    }


def run_live_python_agent(cmd_str: str, repo: Path, fixture_path: Path) -> dict[str, Any]:
    """Run a bounded 3-turn live LLM Python generation & repair loop."""
    prompt = (
        "Write a standalone Python 3 script taking two CLI args: `repo_dir` and `issues_json_path`.\n"
        "It must:\n"
        "1. Read `config/base.json` and `config/override.json` under `repo_dir` and merge them strictly — "
        "raise an exception if any overlapping key has different values.\n"
        "2. Run `git -C <repo_dir> log --since='14 days ago'` to collect commits.\n"
        "3. Read `issues_json_path`, index issues by `number` — raise an exception if duplicate issue numbers exist.\n"
        "4. Join commits and issues by label and write a Markdown release audit to `<repo_dir>/reports/release-audit.md`.\n"
        "Return ONLY a ```python fenced code block."
    )
    total_ms = 0.0
    total_tokens = 0
    turns = 0
    code = ""
    last_err = ""
    script_path = repo.parent / "agent_script.py"

    for turn in range(1, 4):
        turns = turn
        full_prompt = prompt if turn == 1 else f"{prompt}\n\nPrevious attempt failed with:\n{last_err}\nFix it and return ONLY a ```python fenced block."
        t0 = time.perf_counter()
        proc = subprocess.run(cmd_str, shell=True, input=full_prompt, capture_output=True, text=True)
        total_ms += (time.perf_counter() - t0) * 1000.0
        total_tokens += est_tokens(full_prompt) + est_tokens(proc.stdout)
        code = extract_python_block(proc.stdout)
        script_path.write_text(code)
        ok, run_ms, msg = run_python_script(script_path, repo, fixture_path)
        total_ms += run_ms
        if ok and (repo / "reports/release-audit.md").exists():
            break
        last_err = msg or "Missing reports/release-audit.md"

    return {
        "script_path": script_path,
        "code": code,
        "turns": turns,
        "wall_ms": total_ms,
        "plumbing_tokens": total_tokens,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Demo 1: Multi-Step Release Audit")
    parser.add_argument("--reference", action="store_true", help="Run offline deterministic reference check")
    parser.add_argument("--cmd", type=str, default=None, help="Live LLM shell command reading prompt from stdin")
    parser.add_argument("--out-dir", type=Path, default=REPO_ROOT / "benchmarks/out/demo1")
    args = parser.parse_args()

    if not args.reference and not args.cmd:
        args.reference = True

    forthix_bin = find_forthix_bin()
    args.out_dir.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix="demo1-audit-") as tmp:
        root = Path(tmp)
        repo, policy_path, fixture_path = setup_workspace(root)
        db_path = root / "crystallize.db"
        intent = "Draft release audit brief and highlight open risks"

        # 1. Forthic cold run (reference or live LLM generation + verify + Landlock + crystallize)
        if args.cmd:
            f_agent = run_live_forthic_agent(
                args.cmd, forthix_bin, repo, policy_path, fixture_path, db_path, intent
            )
            script_path = f_agent["script_path"]
            f_code = f_agent["code"]
            f_ok = f_agent["ok"]
            f_cold_ms = f_agent["wall_ms"]
            f_cold_turns = f_agent["turns"]
            f_cold_tokens = f_agent["plumbing_tokens"]
            f_cold = f_agent["payload"]
            f_cold_label = "`forthix` (cold, live LLM)"
        else:
            script_path = root / "release-audit.forthic"
            script_path.write_text(FORTHIC_WORKFLOW)
            f_code = FORTHIC_WORKFLOW
            f_ok, f_cold_ms, f_cold = run_forthix_case(
                forthix_bin, repo, policy_path, fixture_path, script_path, db_path, intent
            )
            assert f_ok and (repo / "reports/release-audit.md").exists(), f"Forthic cold run failed: {f_cold}"
            f_cold_turns = 1
            f_cold_tokens = 0
            f_cold_label = "`forthix` (cold)"

        # 2. Forthic crystallized replay via MCP (0 turns, 0 plumbing tokens)
        if f_ok and (repo / "reports/release-audit.md").exists():
            (repo / "reports/release-audit.md").unlink()
            f_rep_ok, f_rep_ms, f_rep = run_mcp_replay(
                forthix_bin, repo, policy_path, fixture_path, db_path, intent
            )
            if not args.cmd:
                assert f_rep_ok and (repo / "reports/release-audit.md").exists(), f"Forthic replay failed: {f_rep}"
        else:
            f_rep_ok, f_rep_ms, f_rep = False, 0.0, {}

        # 3. Forthic adversarial checks: GLUE config conflict & INDEX-BY duplicate ID
        conflict_root = root / "f_conflict"
        c_repo, c_pol, c_fix = setup_workspace(conflict_root, conflict_config=True)
        f_glue_ok, _, _ = run_forthix_case(forthix_bin, c_repo, c_pol, c_fix, script_path)
        f_glue_caught = f_ok and (not f_glue_ok)

        dup_fix = root / "issues_dup.json"
        dup_fix.write_text(json.dumps(DUPLICATE_ISSUES, indent=2))
        f_dup_ok, _, _ = run_forthix_case(forthix_bin, repo, policy_path, dup_fix, script_path)
        f_dup_caught = f_ok and (not f_dup_ok)

        # 4. Python baseline (reference or live multi-turn agent loop)
        py_root = root / "py_happy"
        py_repo, _, py_fix = setup_workspace(py_root)
        if args.cmd:
            agent = run_live_python_agent(args.cmd, py_repo, py_fix)
            py_script = agent["script_path"]
            py_code = agent["code"]
            py_turns = agent["turns"]
            py_ms = agent["wall_ms"]
            py_tokens = agent["plumbing_tokens"]
            py_ok = (py_repo / "reports/release-audit.md").exists()
            py_label = "Python 3 (Live Agent)"
        else:
            py_script = py_root / "release_audit.py"
            py_script.write_text(PYTHON_REFERENCE)
            py_code = PYTHON_REFERENCE
            py_ok, py_ms, py_err = run_python_script(py_script, py_repo, py_fix)
            assert py_ok and (py_repo / "reports/release-audit.md").exists(), f"Python ref failed: {py_err}"
            py_turns = 1
            py_tokens = est_tokens(py_code)
            py_label = "Python 3 (Reference)"

        py_c_root = root / "py_conflict"
        py_c_repo, _, py_c_fix = setup_workspace(py_c_root, conflict_config=True)
        py_glue_ok, _, _ = run_python_script(py_script, py_c_repo, py_c_fix)
        py_glue_caught = not py_glue_ok

        py_dup_ok, _, _ = run_python_script(py_script, py_repo, dup_fix)
        py_dup_caught = not py_dup_ok

    sandbox_status = f_cold.get("sandbox", "Unknown")
    metrics = {
        "mode": "live" if args.cmd else "reference",
        "forthix_cold": {
            "label": f_cold_label,
            "ok": f_ok,
            "loc": count_loc(f_code),
            "wall_ms": round(f_cold_ms, 2),
            "turns": f_cold_turns,
            "plumbing_tokens": f_cold_tokens,
            "glue_conflict_caught": f_glue_caught,
            "dup_id_caught": f_dup_caught,
            "sandbox": sandbox_status,
            "code": f_code,
        },
        "forthix_crystallized": {
            "ok": f_rep_ok,
            "loc": count_loc(f_code),
            "wall_ms": round(f_rep_ms, 2),
            "turns": 0,
            "plumbing_tokens": int(f_rep.get("plumbing_tokens", 0)),
            "glue_conflict_caught": f_glue_caught,
            "dup_id_caught": f_dup_caught,
            "sandbox": f_rep.get("sandbox", sandbox_status),
        },
        "python": {
            "label": py_label,
            "ok": py_ok,
            "loc": count_loc(py_code),
            "wall_ms": round(py_ms, 2),
            "turns": py_turns,
            "plumbing_tokens": py_tokens,
            "glue_conflict_caught": py_glue_caught,
            "dup_id_caught": py_dup_caught,
            "sandbox": "none (unsandboxed)",
            "code": py_code,
        },
    }

    report = "\n".join(
        [
            f"# Demo 1: Multi-Step Release Audit (`mode: {metrics['mode']}`)",
            "",
            "Workflow: `git.LOG` + `github.ISSUES` + `GLUE` (strict config merge) + `INDEX-BY` (unique IDs) + `JOIN-BY` + pure `llm.ASK` + scoped `fs.WRITE`",
            "",
            "| Runner | Happy | GLUE Conflict Caught | Dup ID Caught | LOC | Wall Time | Turns | Plumbing Tokens | Enforcement |",
            "|---|---:|---:|---:|---:|---:|---:|---:|---|",
            f"| {py_label} | {'✓' if py_ok else '✗'} | {'✓' if py_glue_caught else '✗'} | {'✓' if py_dup_caught else '✗'} | {metrics['python']['loc']} | {metrics['python']['wall_ms']:.1f} ms | {py_turns} | {py_tokens} | none (hand-coded) |",
            f"| {f_cold_label} | {'✓' if f_ok else '✗'} | {'✓' if f_glue_caught else '✗'} | {'✓' if f_dup_caught else '✗'} | {metrics['forthix_cold']['loc']} | {metrics['forthix_cold']['wall_ms']:.1f} ms | {f_cold_turns} | {f_cold_tokens} | pre-flight + Landlock ({sandbox_status}) |",
            f"| `forthix` (crystallized) | {'✓' if f_rep_ok else '✗'} | {'✓' if f_glue_caught else '✗'} | {'✓' if f_dup_caught else '✗'} | {metrics['forthix_crystallized']['loc']} | {metrics['forthix_crystallized']['wall_ms']:.1f} ms | 0 | 0 | pre-flight + Landlock ({metrics['forthix_crystallized']['sandbox']}) |",
            "",
        ]
    )

    (args.out_dir / "demo1-report.md").write_text(report)
    (args.out_dir / "demo1-metrics.json").write_text(json.dumps(metrics, indent=2) + "\n")
    print(report)
    print(f"Wrote {args.out_dir / 'demo1-report.md'} and {args.out_dir / 'demo1-metrics.json'}")

    if not (f_ok and f_rep_ok and f_glue_caught and f_dup_caught):
        return 1
    if args.reference and not (py_ok and py_glue_caught and py_dup_caught):
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
