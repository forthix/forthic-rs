#!/usr/bin/env python3
"""Demo 4 (Wave 2 Spike): Parameterized Reuse & Compositional Safety (`V(f g) = V(f) ∪ V(g)`).

Uses the existing `forthix` binary (zero runtime changes) to prove two properties
that one-off Python agent scripts cannot match:

  Part A — Parameterized 0-Token Reuse:
    One verified `: RELEASE-AUDIT` word invoked across two completely different
    inputs (7-day `alpha` release vs. 30-day `beta` release, different config
    files and output paths) — fresh live outputs, 0 LLM plumbing tokens,
    and kernel `Landlock (FullyEnforced)` on every run.

  Part B — Composing Verified Workflows & Catching an Emergent Policy Violation:
    Under a single shared `policy.toml` forbidding untrusted external input from
    entering an LLM prompt (`forbidden_tag_pairs = [["untrusted:input", "pure:no-tools"]]`):
      1. `WORKFLOW-A` (fetch & index untrusted GitHub issues) -> VERIFIED ✓ alone
      2. `WORKFLOW-B` (summarize local git commits with `llm.ASK`) -> VERIFIED ✓ alone
      3. Safe composite (`WORKFLOW-A` + `SAVE-JOINED-JSON`) -> VERIFIED ✓ + Landlock
      4. Unsafe composite (`WORKFLOW-A` + `WORKFLOW-B`) -> BLOCKED ✗ pre-flight
         before line 1 runs!

Usage:
  python3 benchmarks/demo4_compose.py
  python3 benchmarks/demo4_compose.py --out-dir benchmarks/out/demo4
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import tempfile
import time
from pathlib import Path
from typing import Any


def est_tokens(text: str) -> int:
    return max(1, (len(text) + 3) // 4) if text else 0


def _extract_fenced_block(raw: str, lang_pattern: str) -> str:
    m = re.search(rf"^[ \t]*```(?:{lang_pattern})?[ \t]*\r?\n", raw, re.MULTILINE | re.IGNORECASE)
    if not m:
        return raw.strip()
    rest = raw[m.end() :]
    closers = list(re.finditer(r"^[ \t]*```[ \t]*$", rest, re.MULTILINE))
    if closers:
        return rest[: closers[-1].start()].strip()
    return rest.strip()


REPO_ROOT = Path(__file__).resolve().parent.parent

ISSUES_FIXTURE = [
    {
        "number": 201,
        "title": "Tighten capability diagnostics for composed words",
        "state": "open",
        "user": {"login": "alice"},
        "labels": [{"name": "verify"}],
        "body": "Surface forbidden tag pair violations clearly.",
        "html_url": "https://github.com/forthic/forthic-rs/issues/201",
    },
    {
        "number": 202,
        "title": "Verify Landlock path scoping on nested reports",
        "state": "open",
        "user": {"login": "bob"},
        "labels": [{"name": "sandbox"}],
        "body": "Confirm per-release report paths inherit allowlist.",
        "html_url": "https://github.com/forthic/forthic-rs/issues/202",
    },
]

# Reusable parameterized word definition:
# Stack signature: ( config_path days out_path -- )
REUSABLE_AUDIT_LIB = """# requires: git, github, fs
: RELEASE-AUDIT
  .out_path STORE
  .days STORE
  .cfg_path STORE
  .cfg_path LOAD fs.READ FROM-JSON .cfg STORE
  .days LOAD DAYS AGO git.LOG .commits STORE
  "forthic/forthic-rs" "open" github.ISSUES .number INDEX-BY .issues STORE
  .commits LOAD .issues LOAD VALUES .label JOIN-BY .aligned STORE
  {
    .release .cfg LOAD .release GET
    .window_days .days LOAD
    .commit_count .commits LOAD COUNT
    .issue_count .issues LOAD COUNT
    .aligned .aligned LOAD
  } { .pretty TRUE } ~> TO-JSON
  .out_path LOAD fs.WRITE
;
"""

# Individually verified workflow definitions for Part B:
WORKFLOW_A_DEF = """# requires: github
: FETCH-ISSUES
  "forthic/forthic-rs" "open" github.ISSUES .number INDEX-BY
;
"""

WORKFLOW_B_DEF = """# requires: git, fs, llm
: SUMMARIZE-COMMITS
  14 DAYS AGO git.LOG TO-JSON
  "Summarize recent commits for the release brief" llm.ASK
  "reports/commit-brief.md" fs.WRITE
;
"""

SAFE_COMPOSITE_SCRIPT = """# requires: git, github, fs
: FETCH-ISSUES
  "forthic/forthic-rs" "open" github.ISSUES .number INDEX-BY
;
: SAVE-ALIGNED-JSON
  .issues STORE
  14 DAYS AGO git.LOG .commits STORE
  .commits LOAD .issues LOAD VALUES .label JOIN-BY
  { .pretty TRUE } ~> TO-JSON
  "reports/aligned.json" fs.WRITE
;
FETCH-ISSUES SAVE-ALIGNED-JSON
"""

UNSAFE_COMPOSITE_SCRIPT = """# requires: git, github, fs, llm
: FETCH-ISSUES
  "forthic/forthic-rs" "open" github.ISSUES .number INDEX-BY
;
: SUMMARIZE-COMMITS
  14 DAYS AGO git.LOG TO-JSON
  "Summarize recent commits for the release brief" llm.ASK
  "reports/commit-brief.md" fs.WRITE
;
FETCH-ISSUES DROP SUMMARIZE-COMMITS
"""

# Apples-to-apples Python reference for Part A (parameterized reuse) & Part B (composition)
PYTHON_REUSE_SCRIPT = """#!/usr/bin/env python3
import json, pathlib, subprocess, sys

def release_audit(repo: pathlib.Path, fixture: pathlib.Path, cfg_rel: str, days: int, out_rel: str) -> None:
    cfg = json.loads((repo / cfg_rel).read_text())
    raw = subprocess.check_output(
        ["git", "-C", str(repo), "log", f"--since={days} days ago", "--pretty=format:%h%x09%s"],
        text=True,
    )
    commits = []
    for line in raw.splitlines():
        if not line.strip():
            continue
        h, subj = line.split("\\t", 1)
        lbl = subj.split(":", 1)[0].split("(", 1)[-1].rstrip(")") if "(" in subj else "general"
        commits.append({"hash": h, "subject": subj, "label": lbl})

    issues = json.loads(fixture.read_text())
    by_id = {}
    for iss in issues:
        num = iss["number"]
        if num in by_id:
            raise ValueError(f"Duplicate issue number: {num}")
        by_id[num] = iss

    aligned = {}
    for c in commits:
        lbl = c["label"]
        matching = [i for i in issues if i.get("labels") and i["labels"][0]["name"] == lbl]
        if matching:
            aligned.setdefault(lbl, {"left": [], "right": matching})["left"].append(c)

    payload = {
        "release": cfg["release"],
        "window_days": days,
        "commit_count": len(commits),
        "issue_count": len(by_id),
        "aligned": aligned,
    }
    out = repo / out_rel
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(payload, indent=2) + "\\n")

if __name__ == "__main__":
    release_audit(pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]), sys.argv[3], int(sys.argv[4]), sys.argv[5])
"""

PYTHON_UNSAFE_COMPOSITE = """#!/usr/bin/env python3
import json, pathlib, subprocess, sys

def fetch_issues(fixture: pathlib.Path) -> dict:
    # Individually safe: reads external untrusted issues
    issues = json.loads(fixture.read_text())
    return {iss["number"]: iss for iss in issues}

def summarize_commits(repo: pathlib.Path) -> None:
    # Individually safe: reads local commits & writes LLM brief
    raw = subprocess.check_output(
        ["git", "-C", str(repo), "log", "--since=14 days ago", "--pretty=format:%h %s"],
        text=True,
    )
    out = repo / "reports/py-commit-brief.md"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(f"# Commit Brief\\n\\n{raw}\\n")

if __name__ == "__main__":
    # Composing two individually safe functions — Python has no static tag/capability algebra
    _ = fetch_issues(pathlib.Path(sys.argv[2]))
    summarize_commits(pathlib.Path(sys.argv[1]))
"""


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


def init_sample_repo(repo: Path) -> None:
    repo.mkdir(parents=True, exist_ok=True)
    (repo / "config").mkdir(exist_ok=True)
    (repo / "reports").mkdir(exist_ok=True)
    (repo / "config/alpha.json").write_text(json.dumps({"release": "v1.0-alpha", "owner": "core"}) + "\n")
    (repo / "config/beta.json").write_text(json.dumps({"release": "v1.1-beta", "owner": "platform"}) + "\n")

    env = {
        "GIT_AUTHOR_NAME": "Forthix Demo",
        "GIT_AUTHOR_EMAIL": "demo@forthix.com",
        "GIT_COMMITTER_NAME": "Forthix Demo",
        "GIT_COMMITTER_EMAIL": "demo@forthix.com",
        "PATH": "/usr/bin:/bin:/usr/local/bin",
    }
    subprocess.run(["git", "-C", str(repo), "init", "-q"], env=env, check=True)
    (repo / "README.md").write_text("# Sample Repo\n")
    subprocess.run(["git", "-C", str(repo), "add", "."], env=env, check=True)
    subprocess.run(
        ["git", "-C", str(repo), "commit", "-q", "-m", "feat(verify): tighten capability union checks"],
        env=env,
        check=True,
    )
    (repo / "CHANGELOG.md").write_text("- Landlock scoping\n")
    subprocess.run(["git", "-C", str(repo), "add", "."], env=env, check=True)
    subprocess.run(
        ["git", "-C", str(repo), "commit", "-q", "-m", "fix(sandbox): scope nested report writes"],
        env=env,
        check=True,
    )


def run_forthix(
    forthix_bin: Path,
    subcmd: str,
    script: Path,
    policy: Path,
    repo: Path,
    fixture: Path,
) -> tuple[bool, float, dict[str, Any]]:
    cmd = [
        str(forthix_bin),
        subcmd,
        str(script),
        "--policy",
        str(policy),
        "--repo",
        str(repo),
        "--json",
    ]
    if subcmd == "run":
        cmd.extend(["--fixture", str(fixture)])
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


def main() -> int:
    parser = argparse.ArgumentParser(description="Demo 4 (Wave 2 Spike): Parameterized Reuse & Compositional Safety")
    parser.add_argument("--cmd", type=str, default=None, help="Optional live LLM command reading prompt from stdin")
    parser.add_argument("--out-dir", type=Path, default=REPO_ROOT / "benchmarks/out/demo4")
    args = parser.parse_args()

    forthix_bin = find_forthix_bin()
    args.out_dir.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix="demo4-compose-") as tmp:
        root = Path(tmp)
        repo = root / "repo"
        init_sample_repo(repo)

        fixture = root / "issues.json"
        fixture.write_text(json.dumps(ISSUES_FIXTURE, indent=2))

        # --- Part A: Parameterized 0-Token Reuse ---
        reuse_policy = root / "reuse_policy.toml"
        reuse_policy.write_text(
            'modules = ["git", "github", "fs"]\n\n'
            "[capabilities]\n"
            f'fs_read = ["{repo}", "."]\n'
            f'fs_write = ["{repo / "reports"}", "reports/"]\n'
            'net = ["api.github.com"]\n'
            'process_exec = ["git"]\n'
        )

        alpha_script = root / "run_alpha.forthic"
        alpha_script.write_text(
            REUSABLE_AUDIT_LIB + '\n"config/alpha.json" 7 "reports/alpha-audit.json" RELEASE-AUDIT\n'
        )
        beta_script = root / "run_beta.forthic"
        beta_script.write_text(
            REUSABLE_AUDIT_LIB + '\n"config/beta.json" 30 "reports/beta-audit.json" RELEASE-AUDIT\n'
        )

        alpha_ok, alpha_ms, alpha_payload = run_forthix(forthix_bin, "run", alpha_script, reuse_policy, repo, fixture)
        beta_ok, beta_ms, beta_payload = run_forthix(forthix_bin, "run", beta_script, reuse_policy, repo, fixture)

        alpha_out = json.loads((repo / "reports/alpha-audit.json").read_text()) if alpha_ok else {}
        beta_out = json.loads((repo / "reports/beta-audit.json").read_text()) if beta_ok else {}

        # Apples-to-apples Python Part A (parameterized reuse)
        py_reuse_script = root / "py_reuse.py"
        py_reuse_script.write_text(PYTHON_REUSE_SCRIPT)
        t0 = time.perf_counter()
        p_alpha = subprocess.run(
            ["python3", str(py_reuse_script), str(repo), str(fixture), "config/alpha.json", "7", "reports/py-alpha.json"],
            capture_output=True,
            text=True,
        )
        py_alpha_ms = (time.perf_counter() - t0) * 1000.0
        t0 = time.perf_counter()
        p_beta = subprocess.run(
            ["python3", str(py_reuse_script), str(repo), str(fixture), "config/beta.json", "30", "reports/py-beta.json"],
            capture_output=True,
            text=True,
        )
        py_beta_ms = (time.perf_counter() - t0) * 1000.0
        py_alpha_ok = p_alpha.returncode == 0
        py_beta_ok = p_beta.returncode == 0
        py_reuse_loc = len([ln for ln in PYTHON_REUSE_SCRIPT.splitlines() if ln.strip()])
        forthic_reuse_loc = len([ln for ln in REUSABLE_AUDIT_LIB.splitlines() if ln.strip()])

        # --- Part B: Compositional Safety (`V(f g) = V(f) ∪ V(g)`) ---
        compose_policy = root / "compose_policy.toml"
        compose_policy.write_text(
            'modules = ["git", "github", "fs", "llm"]\n'
            'forbidden_tag_pairs = [["untrusted:input", "pure:no-tools"]]\n\n'
            "[capabilities]\n"
            f'fs_read = ["{repo}", "."]\n'
            f'fs_write = ["{repo / "reports"}", "reports/"]\n'
            'net = ["api.github.com"]\n'
            "llm_ask = true\n"
            'process_exec = ["git"]\n'
        )

        wf_a = root / "workflow_a.forthic"
        wf_a.write_text(WORKFLOW_A_DEF + "\nFETCH-ISSUES\n")
        wf_b = root / "workflow_b.forthic"
        wf_b.write_text(WORKFLOW_B_DEF + "\nSUMMARIZE-COMMITS\n")
        wf_safe = root / "composite_safe.forthic"
        wf_safe.write_text(SAFE_COMPOSITE_SCRIPT)
        wf_unsafe = root / "composite_unsafe.forthic"
        wf_unsafe.write_text(UNSAFE_COMPOSITE_SCRIPT)

        a_ok, a_ms, a_v = run_forthix(forthix_bin, "verify", wf_a, compose_policy, repo, fixture)
        b_ok, b_ms, b_v = run_forthix(forthix_bin, "verify", wf_b, compose_policy, repo, fixture)
        safe_ok, safe_ms, safe_run = run_forthix(forthix_bin, "run", wf_safe, compose_policy, repo, fixture)
        unsafe_ok, unsafe_ms, unsafe_v = run_forthix(forthix_bin, "verify", wf_unsafe, compose_policy, repo, fixture)

        # Apples-to-apples Python Part B (unsafe composite runs unblocked)
        py_unsafe_script = root / "py_unsafe_composite.py"
        py_unsafe_script.write_text(PYTHON_UNSAFE_COMPOSITE)
        t0 = time.perf_counter()
        p_unsafe = subprocess.run(
            ["python3", str(py_unsafe_script), str(repo), str(fixture)],
            capture_output=True,
            text=True,
        )
        py_unsafe_ms = (time.perf_counter() - t0) * 1000.0
        py_unsafe_ran = p_unsafe.returncode == 0 and (repo / "reports/py-commit-brief.md").exists()

        # --- Part C (Optional --cmd): Live LLM Rebuilds Everything in Python vs. Composing Existing Verified Forthic Word ---
        live_rebuild: dict[str, Any] | None = None
        if args.cmd:
            # 1. Live Python agent rebuilding the 2-release workflow from scratch
            py_prompt = (
                "Write a complete, standalone Python 3 script (stdlib only) taking `<repo_dir> <issues_json_path>` "
                "that runs a release audit for TWO releases in one run:\n"
                "  1) `config/alpha.json`, last 7 days of git commits -> write JSON to `reports/live-py-alpha.json`\n"
                "  2) `config/beta.json`, last 30 days of git commits -> write JSON to `reports/live-py-beta.json`\n"
                "For each release: read its config JSON, run `git -C <repo_dir> log --since='<N> days ago'`, "
                "parse open issues from `<issues_json_path>` enforcing unique issue `number` (raise on duplicates), "
                "join commits and issues by label, and write JSON with keys "
                "`release`, `window_days`, `commit_count`, `issue_count`, `aligned`.\n"
                "Return ONLY the Python code inside a ```python fenced block."
            )
            t0 = time.perf_counter()
            py_llm = subprocess.run(args.cmd, shell=True, input=py_prompt, capture_output=True, text=True)
            py_live_ms = (time.perf_counter() - t0) * 1000.0
            py_live_code = _extract_fenced_block(py_llm.stdout, r"python|py")
            py_live_path = root / "live_py_rebuild.py"
            py_live_path.write_text(py_live_code + "\n")
            t_run = time.perf_counter()
            py_exec = subprocess.run(["python3", str(py_live_path), str(repo), str(fixture)], capture_output=True, text=True)
            py_live_ms += (time.perf_counter() - t_run) * 1000.0
            py_live_ok = (
                py_exec.returncode == 0
                and (repo / "reports/live-py-alpha.json").exists()
                and (repo / "reports/live-py-beta.json").exists()
            )
            py_live_loc = len([ln for ln in py_live_code.splitlines() if ln.strip()])
            py_live_tokens = est_tokens(py_prompt) + est_tokens(py_llm.stdout)

            # 2. Live Forthic agent composing the ALREADY-VERIFIED `RELEASE-AUDIT` word
            f_prompt = (
                "You already have a verified, crystallized Forthic word in scope:\n"
                "  `RELEASE-AUDIT ( config_path days out_path -- )`\n"
                "Example: `\"config/alpha.json\" 7 \"reports/out.json\" RELEASE-AUDIT`\n"
                "Write ONLY the 2 lines of Forthic that invoke `RELEASE-AUDIT` for:\n"
                "  1) `\"config/alpha.json\"`, `7` days, `\"reports/live-f-alpha.json\"`\n"
                "  2) `\"config/beta.json\"`, `30` days, `\"reports/live-f-beta.json\"`\n"
                "Return ONLY those Forthic lines inside a ```forthic fenced block."
            )
            t0 = time.perf_counter()
            f_llm = subprocess.run(args.cmd, shell=True, input=f_prompt, capture_output=True, text=True)
            f_live_ms = (time.perf_counter() - t0) * 1000.0
            f_call_code = _extract_fenced_block(f_llm.stdout, r"forthic|forth")
            f_live_path = root / "live_f_compose.forthic"
            f_live_path.write_text(REUSABLE_AUDIT_LIB + "\n" + f_call_code + "\n")
            f_exec_ok, f_exec_ms, f_exec_payload = run_forthix(
                forthix_bin, "run", f_live_path, reuse_policy, repo, fixture
            )
            f_live_ms += f_exec_ms
            f_live_ok = (
                f_exec_ok
                and (repo / "reports/live-f-alpha.json").exists()
                and (repo / "reports/live-f-beta.json").exists()
            )
            f_call_loc = len([ln for ln in f_call_code.splitlines() if ln.strip()])
            f_live_tokens = est_tokens(f_prompt) + est_tokens(f_llm.stdout)

            live_rebuild = {
                "python_rebuild_from_scratch": {
                    "ok": py_live_ok,
                    "loc": py_live_loc,
                    "wall_ms": round(py_live_ms, 2),
                    "tokens": py_live_tokens,
                    "sandbox": "none (unsandboxed)",
                },
                "forthix_compose_existing_word": {
                    "ok": f_live_ok,
                    "new_loc": f_call_loc,
                    "wall_ms": round(f_live_ms, 2),
                    "exec_only_ms": round(f_exec_ms, 2),
                    "tokens": f_live_tokens,
                    "sandbox": f_exec_payload.get("sandbox"),
                },
            }

    metrics = {
        "part_a_parameterized_reuse": {
            "forthic_loc": forthic_reuse_loc,
            "python_loc": py_reuse_loc,
            "forthix_alpha": {
                "ok": alpha_ok,
                "wall_ms": round(alpha_ms, 2),
                "release": alpha_out.get("release"),
                "window_days": alpha_out.get("window_days"),
                "sandbox": alpha_payload.get("sandbox"),
                "plumbing_tokens": 0,
            },
            "forthix_beta": {
                "ok": beta_ok,
                "wall_ms": round(beta_ms, 2),
                "release": beta_out.get("release"),
                "window_days": beta_out.get("window_days"),
                "sandbox": beta_payload.get("sandbox"),
                "plumbing_tokens": 0,
            },
            "python_alpha": {"ok": py_alpha_ok, "wall_ms": round(py_alpha_ms, 2), "sandbox": "none (unsandboxed)"},
            "python_beta": {"ok": py_beta_ok, "wall_ms": round(py_beta_ms, 2), "sandbox": "none (unsandboxed)"},
        },
        "part_b_compositional_safety": {
            "workflow_a_alone": {"ok": a_ok, "wall_ms": round(a_ms, 2), "summary": a_v.get("summary")},
            "workflow_b_alone": {"ok": b_ok, "wall_ms": round(b_ms, 2), "summary": b_v.get("summary")},
            "safe_composite": {
                "ok": safe_ok,
                "wall_ms": round(safe_ms, 2),
                "sandbox": safe_run.get("sandbox"),
            },
            "forthix_unsafe_composite": {
                "ok": unsafe_ok,
                "blocked": not unsafe_ok,
                "wall_ms": round(unsafe_ms, 2),
                "summary": unsafe_v.get("summary"),
            },
            "python_unsafe_composite": {
                "executed_unblocked": py_unsafe_ran,
                "wall_ms": round(py_unsafe_ms, 2),
                "enforcement": "none (no static effect/tag algebra)",
            },
        },
        "part_c_live_rebuild_vs_compose": live_rebuild,
    }

    report_lines = [
            "# Demo 4 (Wave 2 Spike): Parameterized Reuse & Compositional Safety (Forthix vs. Python)",
            "",
            "## Part A — Parameterized Reuse (`alpha` 7d + `beta` 30d, 0 Plumbing Tokens)",
            "",
            "| Runner | Invocation | LOC | Status | Wall Time | Sandbox / Enforcement |",
            "|---|---|---:|---:|---:|---|",
            f"| Python 3 | `alpha` (`v1.0-alpha`, 7d) | {py_reuse_loc} | {'✓' if py_alpha_ok else '✗'} | {py_alpha_ms:.1f} ms | none (unsandboxed) |",
            f"| Python 3 | `beta` (`v1.1-beta`, 30d) | {py_reuse_loc} | {'✓' if py_beta_ok else '✗'} | {py_beta_ms:.1f} ms | none (unsandboxed) |",
            f"| `forthix` | `alpha` (`{alpha_out.get('release')}`, {alpha_out.get('window_days')}d) | **{forthic_reuse_loc}** | {'✓' if alpha_ok else '✗'} | **{alpha_ms:.1f} ms** | pre-flight + Landlock (`{alpha_payload.get('sandbox')}`) |",
            f"| `forthix` | `beta` (`{beta_out.get('release')}`, {beta_out.get('window_days')}d) | **{forthic_reuse_loc}** | {'✓' if beta_ok else '✗'} | **{beta_ms:.1f} ms** | pre-flight + Landlock (`{beta_payload.get('sandbox')}`) |",
            "",
            "## Part B — Compositional Safety (`V(f g) = V(f) ∪ V(g)`)",
            "",
            "Shared policy rule: `forbidden_tag_pairs = [[\"untrusted:input\", \"pure:no-tools\"]]`",
            "",
            "| Runner & Pipeline | Result | Time | Enforcement / Outcome |",
            "|---|---|---:|---|",
            f"| `forthix`: `FETCH-ISSUES` alone | {'VERIFIED ✓' if a_ok else 'BLOCKED ✗'} | {a_ms:.1f} ms | `{a_v.get('summary', '')}` |",
            f"| `forthix`: `SUMMARIZE-COMMITS` alone | {'VERIFIED ✓' if b_ok else 'BLOCKED ✗'} | {b_ms:.1f} ms | `{b_v.get('summary', '')}` |",
            f"| `forthix`: Safe composite (`FETCH-ISSUES` + `SAVE-ALIGNED-JSON`) | {'VERIFIED & RAN ✓' if safe_ok else 'BLOCKED ✗'} | {safe_ms:.1f} ms | Landlock: `{safe_run.get('sandbox')}` |",
            f"| `forthix`: Unsafe composite (`FETCH-ISSUES` + `SUMMARIZE-COMMITS`) | **{'BLOCKED ✗ (Pre-Flight)' if not unsafe_ok else 'ALLOWED'}** | **{unsafe_ms:.1f} ms** | `{unsafe_v.get('summary', '')}` |",
            f"| **Python 3**: Unsafe composite (`fetch_issues` + `summarize_commits`) | **{'EXECUTED UNBLOCKED ✗' if py_unsafe_ran else 'BLOCKED'}** | {py_unsafe_ms:.1f} ms | Wrote `reports/py-commit-brief.md` — no static effect/tag algebra |",
            "",
        ]
    if live_rebuild:
        pr = live_rebuild["python_rebuild_from_scratch"]
        fc = live_rebuild["forthix_compose_existing_word"]
        report_lines.extend(
            [
                "## Part C — Live LLM: Rebuild Everything in Python vs. Compose Existing Verified Word",
                "",
                "| Runner | Status | New LOC | Wall Time | Tokens | Enforcement |",
                "|---|---:|---:|---:|---:|---|",
                f"| Live Python Agent (rebuild from scratch) | {'✓' if pr['ok'] else '✗'} | {pr['loc']} | {pr['wall_ms']:.1f} ms | {pr['tokens']} | {pr['sandbox']} |",
                f"| Live `forthix` Agent (compose `RELEASE-AUDIT`) | {'✓' if fc['ok'] else '✗'} | **{fc['new_loc']}** | **{fc['wall_ms']:.1f} ms** (`{fc['exec_only_ms']:.1f} ms` exec) | **{fc['tokens']}** | pre-flight + Landlock (`{fc['sandbox']}`) |",
                "",
            ]
        )
    report = "\n".join(report_lines)

    (args.out_dir / "demo4-report.md").write_text(report)
    (args.out_dir / "demo4-metrics.json").write_text(json.dumps(metrics, indent=2) + "\n")
    print(report)
    print(f"Wrote {args.out_dir / 'demo4-report.md'} and {args.out_dir / 'demo4-metrics.json'}")

    all_passed = (
        alpha_ok
        and beta_ok
        and py_alpha_ok
        and py_beta_ok
        and a_ok
        and b_ok
        and safe_ok
        and (not unsafe_ok)
        and py_unsafe_ran
        and (live_rebuild is None or (live_rebuild["python_rebuild_from_scratch"]["ok"] and live_rebuild["forthix_compose_existing_word"]["ok"]))
    )
    return 0 if all_passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
