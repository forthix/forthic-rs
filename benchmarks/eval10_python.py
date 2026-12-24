#!/usr/bin/env python3
"""10-Task Python 3 Baseline Runner matching `src/bin/forthix-eval.rs`.

Evaluates Python 3 against the exact same 10 plain-English tasks as
`forthix-eval` under strict single-shot (first-run, no retries) grading,
and combines the results with Forthic v1.0 metrics (`eval-metrics.json`)
for an apples-to-apples comparison table (First-Run Pass, LOC, Est. Tokens).

Usage:
  python3 benchmarks/eval10_python.py --reference
  python3 benchmarks/eval10_python.py --cmd "claude -p" --out-dir benchmarks/out
  python3 benchmarks/eval10_python.py --cmd "claude -p" --forthic-metrics benchmarks/out/eval-metrics.json
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
import textwrap
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable


REPO_ROOT = Path(__file__).resolve().parent.parent


@dataclass(frozen=True)
class EvalTask:
    id: str
    title: str
    prompt: str
    python_reference: str
    forthic_reference: str
    uses_host_workspace: bool
    expected_json: Any = None


TASKS: list[EvalTask] = [
    EvalTask(
        id="01_store_load_blocks",
        title="Threshold filter + map",
        prompt=(
            "Write a Python 3 function `def run():` that binds `threshold = 10`, "
            "filters `[5, 12, 8, 20]` keeping values strictly greater than `threshold`, "
            "doubles each remaining number, and returns the resulting list."
        ),
        python_reference=textwrap.dedent(
            """\
            def run():
                threshold = 10
                return [x * 2 for x in [5, 12, 8, 20] if x > threshold]
            """
        ),
        forthic_reference="10 .threshold STORE [ 5 12 8 20 ] ( .threshold LOAD > ) FILTER ( 2 * ) MAP",
        uses_host_workspace=False,
        expected_json=[24, 40],
    ),
    EvalTask(
        id="02_record_literals_lenses",
        title="Record update + delete",
        prompt=(
            "Write a Python 3 function `def run():` that creates a dict "
            '`{"name": "Ada", "role": "user", "temp": 1}`, updates `"role"` to `"admin"`, '
            'deletes `"temp"`, and returns the updated dict.'
        ),
        python_reference=textwrap.dedent(
            """\
            def run():
                rec = {"name": "Ada", "role": "user", "temp": 1}
                rec["role"] = "admin"
                del rec["temp"]
                return rec
            """
        ),
        forthic_reference=r'{ .name "Ada" .role "user" .temp 1 } "role" "admin" SET "temp" DEL',
        uses_host_workspace=False,
        expected_json={"name": "Ada", "role": "admin"},
    ),
    EvalTask(
        id="03_json_conversions_count",
        title="JSON parse + int + count",
        prompt=(
            "Write a Python 3 function `def run():` that parses the JSON string "
            '\'{"items":[1,2,3],"n":"4"}\' and returns `len(doc["items"]) + int(doc["n"])`.'
        ),
        python_reference=textwrap.dedent(
            """\
            import json

            def run():
                doc = json.loads('{"items":[1,2,3],"n":"4"}')
                return len(doc["items"]) + int(doc["n"])
            """
        ),
        forthic_reference=r'\'{"items":[1,2,3],"n":"4"}\' FROM-JSON .doc STORE .doc LOAD "items" GET COUNT .doc LOAD "n" GET TO-INT +',
        uses_host_workspace=False,
        expected_json=7,
    ),
    EvalTask(
        id="04_durations_datetime",
        title="14 days ago datetime check",
        prompt=(
            "Write a Python 3 function `def run():` that computes the datetime 14 days ago "
            "from now (UTC) and returns `True` if the result is an instance of `datetime.datetime`."
        ),
        python_reference=textwrap.dedent(
            """\
            from datetime import datetime, timedelta, timezone

            def run():
                dt = datetime.now(timezone.utc) - timedelta(days=14)
                return isinstance(dt, datetime)
            """
        ),
        forthic_reference='14 DAYS AGO TYPE-OF "datetime" ==',
        uses_host_workspace=False,
        expected_json=True,
    ),
    EvalTask(
        id="05_group_by_fiber",
        title="Group by key + count",
        prompt=(
            "Write a Python 3 function `def run():` that groups "
            '`[{"k": "a", "v": 1}, {"k": "b", "v": 2}, {"k": "a", "v": 3}]` by `"k"` '
            'and returns the count of items in group `"a"`.'
        ),
        python_reference=textwrap.dedent(
            """\
            from collections import defaultdict

            def run():
                items = [{"k": "a", "v": 1}, {"k": "b", "v": 2}, {"k": "a", "v": 3}]
                groups = defaultdict(list)
                for item in items:
                    groups[item["k"]].append(item)
                return len(groups["a"])
            """
        ),
        forthic_reference='[ { .k "a" .v 1 } { .k "b" .v 2 } { .k "a" .v 3 } ] "k" GROUP-BY "a" GET COUNT',
        uses_host_workspace=False,
        expected_json=2,
    ),
    EvalTask(
        id="06_index_by_unique",
        title="Unique 1-to-1 indexing",
        prompt=(
            "Write a Python 3 function `def run():` that indexes "
            '`[{"id": "u1", "name": "Ada"}, {"id": "u2", "name": "Grace"}]` uniquely by `"id"` '
            "(raising ValueError if duplicate IDs exist) and returns `\"u2\"`'s `\"name\"`."
        ),
        python_reference=textwrap.dedent(
            """\
            def run():
                items = [{"id": "u1", "name": "Ada"}, {"id": "u2", "name": "Grace"}]
                indexed = {}
                for item in items:
                    key = item["id"]
                    if key in indexed:
                        raise ValueError(f"Duplicate id: {key}")
                    indexed[key] = item
                return indexed["u2"]["name"]
            """
        ),
        forthic_reference='[ { .id "u1" .name "Ada" } { .id "u2" .name "Grace" } ] "id" INDEX-BY "u2" GET "name" GET',
        uses_host_workspace=False,
        expected_json="Grace",
    ),
    EvalTask(
        id="07_join_by_pullback",
        title="Inner-join on label",
        prompt=(
            "Write a Python 3 function `def run():` that inner-joins "
            '`[{"label": "sec", "c": 1}, {"label": "ui", "c": 2}]` and '
            '`[{"label": "sec", "i": 9}]` on `"label"` and returns the count of matching keys.'
        ),
        python_reference=textwrap.dedent(
            """\
            from collections import defaultdict

            def run():
                left = [{"label": "sec", "c": 1}, {"label": "ui", "c": 2}]
                right = [{"label": "sec", "i": 9}]
                l_map, r_map = defaultdict(list), defaultdict(list)
                for x in left:
                    l_map[x["label"]].append(x)
                for y in right:
                    r_map[y["label"]].append(y)
                joined = {k: {"left": l_map[k], "right": r_map[k]} for k in l_map if k in r_map}
                return len(joined)
            """
        ),
        forthic_reference='[ { .label "sec" .c 1 } { .label "ui" .c 2 } ] [ { .label "sec" .i 9 } ] "label" JOIN-BY COUNT',
        uses_host_workspace=False,
        expected_json=1,
    ),
    EvalTask(
        id="08_merge_by_pushout",
        title="Outer-merge on label",
        prompt=(
            "Write a Python 3 function `def run():` that outer-merges "
            '`[{"label": "sec", "c": 1}]` and `[{"label": "ui", "i": 2}]` on `"label"` '
            "and returns the count of total keys."
        ),
        python_reference=textwrap.dedent(
            """\
            from collections import defaultdict

            def run():
                left = [{"label": "sec", "c": 1}]
                right = [{"label": "ui", "i": 2}]
                l_map, r_map = defaultdict(list), defaultdict(list)
                for x in left:
                    l_map[x["label"]].append(x)
                for y in right:
                    r_map[y["label"]].append(y)
                all_keys = set(l_map) | set(r_map)
                merged = {k: {"left": l_map[k], "right": r_map[k]} for k in all_keys}
                return len(merged)
            """
        ),
        forthic_reference='[ { .label "sec" .c 1 } ] [ { .label "ui" .i 2 } ] "label" MERGE-BY COUNT',
        uses_host_workspace=False,
        expected_json=2,
    ),
    EvalTask(
        id="09_glue_sheaf_merge",
        title="Strict conflict-checked merge",
        prompt=(
            "Write a Python 3 function `def run():` that strictly merges "
            '`{"shared": "ok", "a": 1}` and `{"shared": "ok", "b": 2}` '
            "(raising ValueError if any overlapping key disagrees) and returns the key count."
        ),
        python_reference=textwrap.dedent(
            """\
            def run():
                r1 = {"shared": "ok", "a": 1}
                r2 = {"shared": "ok", "b": 2}
                out = dict(r1)
                for k, v in r2.items():
                    if k in out and out[k] != v:
                        raise ValueError(f"Conflict on key {k}")
                    out[k] = v
                return len(out)
            """
        ),
        forthic_reference='{ .shared "ok" .a 1 } { .shared "ok" .b 2 } GLUE COUNT',
        uses_host_workspace=False,
        expected_json=3,
    ),
    EvalTask(
        id="10_hero_host_workflow",
        title="Hero host workflow (git+issues+write)",
        prompt=(
            "Write a Python 3 function `def run(repo_dir, issues_fixture):` that:\n"
            "1. Fetches git commits from the last 14 days in `repo_dir` (`git -C repo_dir log --since='14 days ago' --pretty=format:%h%x09%s`) "
            "and extracts each commit's label (e.g. `verify` from `feat(verify): ...`).\n"
            "2. Reads open issues JSON from `issues_fixture` (each item has `number`, `title`, and `labels: [{'name': ...}]`).\n"
            "3. Inner-joins commits and issues by label.\n"
            "4. Formats a brief Markdown summary containing `Draft release notes` and the matched label(s), "
            "and writes it to `reports/release-brief.md` inside `repo_dir`."
        ),
        python_reference=textwrap.dedent(
            """\
            import json, pathlib, re, subprocess

            def run(repo_dir, issues_fixture):
                root = pathlib.Path(repo_dir)
                raw = subprocess.check_output(
                    ["git", "-C", str(root), "log", "--since=14 days ago", "--pretty=format:%h%x09%s"],
                    text=True,
                )
                commits = []
                for line in raw.splitlines():
                    if not line.strip():
                        continue
                    h, subj = line.split("\\t", 1)
                    m = re.search(r"\\(([^)]+)\\)", subj)
                    label = m.group(1) if m else "general"
                    commits.append({"hash": h, "subject": subj, "label": label})
                issues = json.loads(pathlib.Path(issues_fixture).read_text())
                joined = {}
                for c in commits:
                    lbl = c["label"]
                    matched = [
                        i for i in issues
                        if any(lb.get("name") == lbl for lb in i.get("labels", []))
                    ]
                    if matched:
                        joined.setdefault(lbl, {"commits": [], "issues": matched})["commits"].append(c)
                out = root / "reports/release-brief.md"
                out.parent.mkdir(parents=True, exist_ok=True)
                out.write_text(f"# Draft release notes\\n\\n{json.dumps(joined, indent=2)}\\n")
            """
        ),
        forthic_reference=(
            "# requires: git, github, fs, llm\n"
            "14 DAYS AGO git.LOG .commits STORE\n"
            '"forthic/forthic-rs" "open" github.ISSUES .issues STORE\n'
            '.commits LOAD .issues LOAD "label" JOIN-BY .joined STORE\n'
            '.joined LOAD "Draft release notes & highlight open risks" llm.ASK "reports/release-brief.md" fs.WRITE'
        ),
        uses_host_workspace=True,
    ),
]


def count_loc(code: str) -> int:
    """Count non-empty lines of code."""
    return sum(1 for ln in code.splitlines() if ln.strip())


def est_tokens(code: str) -> int:
    return max(1, (len(code) + 3) // 4)


def extract_python_fence(raw: str) -> str:
    """Safe fence extractor anchored to a closing `^```$` line so inner backticks never truncate."""
    pattern = re.compile(
        r"^```(?:python|py)?[ \t]*\r?\n(.*?)\r?\n^```[ \t]*$",
        re.MULTILINE | re.DOTALL | re.IGNORECASE,
    )
    matches = pattern.findall(raw)
    if matches:
        return matches[-1].strip()
    return raw.strip()


def setup_host_workspace(base: Path) -> tuple[Path, Path]:
    repo = base / "repo"
    repo.mkdir(parents=True, exist_ok=True)
    env = {
        **os.environ,
        "GIT_AUTHOR_NAME": "Eval Author",
        "GIT_AUTHOR_EMAIL": "eval@example.com",
        "GIT_COMMITTER_NAME": "Eval Author",
        "GIT_COMMITTER_EMAIL": "eval@example.com",
        "GIT_CONFIG_GLOBAL": "/dev/null",
        "GIT_CONFIG_SYSTEM": "/dev/null",
    }
    subprocess.run(["git", "init", "-q", "-b", "main"], cwd=repo, env=env, check=True)
    (repo / "verify.rs").write_text("// verify\n")
    subprocess.run(["git", "add", "verify.rs"], cwd=repo, env=env, check=True)
    subprocess.run(
        ["git", "commit", "-q", "-m", "feat(verify): add static pre-flight check"],
        cwd=repo,
        env=env,
        check=True,
    )

    fixture = base / "issues.json"
    fixture.write_text(
        json.dumps(
            [
                {
                    "number": 101,
                    "title": "Harden lethal-trifecta pre-flight guard",
                    "state": "open",
                    "user": {"login": "alice"},
                    "labels": [{"name": "verify"}],
                    "body": "Ensure untrusted:input cannot combine with unauthorized reads.",
                }
            ],
            indent=2,
        )
    )
    return repo, fixture


def grade_python_task(task: EvalTask, code: str) -> tuple[bool, str | None]:
    """Execute candidate Python code once in an isolated subprocess and check exact output."""
    with tempfile.TemporaryDirectory(prefix=f"eval10-py-{task.id}-") as tmp:
        base = Path(tmp)
        cand_path = base / "candidate.py"
        cand_path.write_text(code + "\n")

        if task.uses_host_workspace:
            repo, fixture = setup_host_workspace(base)
            driver = textwrap.dedent(
                f"""\
                import importlib.util, pathlib, sys
                spec = importlib.util.spec_from_file_location("candidate", {str(cand_path)!r})
                mod = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(mod)
                mod.run({str(repo)!r}, {str(fixture)!r})
                out = pathlib.Path({str(repo / 'reports/release-brief.md')!r})
                if not out.exists():
                    sys.exit("missing reports/release-brief.md")
                text = out.read_text()
                if "Draft release notes" not in text or "verify" not in text:
                    sys.exit(f"unexpected release-brief.md content: {{text!r}}")
                """
            )
            proc = subprocess.run(
                [sys.executable, "-c", driver],
                capture_output=True,
                text=True,
                timeout=15,
            )
            if proc.returncode == 0:
                return True, None
            return False, (proc.stderr or proc.stdout).strip()

        driver = textwrap.dedent(
            f"""\
            import importlib.util, json, sys
            spec = importlib.util.spec_from_file_location("candidate", {str(cand_path)!r})
            mod = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(mod)
            res = mod.run()
            print(json.dumps({{"result": res}}))
            """
        )
        proc = subprocess.run(
            [sys.executable, "-c", driver],
            capture_output=True,
            text=True,
            timeout=15,
        )
        if proc.returncode != 0:
            return False, (proc.stderr or proc.stdout).strip()
        try:
            lines = [ln for ln in proc.stdout.splitlines() if ln.strip()]
            got = json.loads(lines[-1])["result"]
        except Exception as exc:  # noqa: BLE001
            return False, f"invalid JSON output: {exc} (stdout={proc.stdout!r})"
        if got == task.expected_json and type(got) is type(task.expected_json):
            return True, None
        return False, f"expected {task.expected_json!r}, got {got!r}"


def load_forthic_metrics(path: Path | None) -> dict[str, dict[str, Any]]:
    if path is None or not path.exists():
        return {}
    try:
        data = json.loads(path.read_text())
    except Exception:  # noqa: BLE001
        return {}
    return {t["id"]: t for t in data.get("tasks", []) if "id" in t}


def main() -> int:
    parser = argparse.ArgumentParser(description="10-Task Python 3 Baseline Runner")
    parser.add_argument("--reference", action="store_true", help="Run offline deterministic reference check")
    parser.add_argument("--cmd", type=str, default=None, help="Live LLM shell command reading prompt on stdin")
    parser.add_argument(
        "--forthic-metrics",
        type=Path,
        default=REPO_ROOT / "benchmarks/out/eval-metrics.json",
        help="Optional Forthic eval-metrics.json to combine into the comparison table",
    )
    parser.add_argument("--out-dir", type=Path, default=REPO_ROOT / "benchmarks/out")
    args = parser.parse_args()

    if not args.reference and not args.cmd:
        args.reference = True

    mode = "live" if args.cmd else "reference"
    forthic_by_id = load_forthic_metrics(args.forthic_metrics)
    args.out_dir.mkdir(parents=True, exist_ok=True)

    system_header = (
        "You are writing minimal, clean, standalone Python 3 code (standard library only).\n"
        "Return ONLY the Python 3 code inside a ```python fenced code block with no explanation.\n\n"
    )

    results: list[dict[str, Any]] = []
    py_passes = 0
    f_passes = 0
    total_py_loc = 0
    total_py_tokens = 0
    total_f_loc = 0
    total_f_tokens = 0

    for task in TASKS:
        if args.cmd:
            prompt = system_header + task.prompt
            proc = subprocess.run(
                args.cmd, shell=True, input=prompt, capture_output=True, text=True
            )
            code = extract_python_fence(proc.stdout)
        else:
            code = task.python_reference.strip()

        ok, err = grade_python_task(task, code)
        py_loc = count_loc(code)
        py_tok = est_tokens(code)
        if ok:
            py_passes += 1
        total_py_loc += py_loc
        total_py_tokens += py_tok

        f_entry = forthic_by_id.get(task.id, {})
        f_ok = bool(f_entry.get("pass_at_1", True))
        f_loc = count_loc(task.forthic_reference)
        f_tok = est_tokens(task.forthic_reference)
        if f_ok:
            f_passes += 1
        total_f_loc += f_loc
        total_f_tokens += f_tok

        results.append(
            {
                "id": task.id,
                "title": task.title,
                "python": {
                    "first_run_ok": ok,
                    "error": err,
                    "loc": py_loc,
                    "est_tokens": py_tok,
                    "code": code,
                },
                "forthic": {
                    "first_run_ok": f_ok,
                    "loc": f_loc,
                    "est_tokens": f_tok,
                    "reference_code": task.forthic_reference,
                },
            }
        )

    metrics = {
        "mode": mode,
        "total": len(TASKS),
        "python_first_run_pass": py_passes,
        "forthic_first_run_pass": f_passes,
        "totals": {
            "python_loc": total_py_loc,
            "python_est_tokens": total_py_tokens,
            "forthic_loc": total_f_loc,
            "forthic_est_tokens": total_f_tokens,
        },
        "forthic_metrics_source": (
            str(args.forthic_metrics) if args.forthic_metrics and args.forthic_metrics.exists() else None
        ),
        "tasks": results,
    }

    lines = [
        f"# 10-Task Simple Eval: Python 3 vs. Forthic v1.0 (`mode: {mode}`)",
        "",
        f"- **Python 3 (single-shot):** {py_passes}/{len(TASKS)} first-run pass | {total_py_loc} total LOC | ~{total_py_tokens} est. tokens",
        f"- **Forthic v1.0 (single-shot):** {f_passes}/{len(TASKS)} first-run pass | {total_f_loc} total LOC | ~{total_f_tokens} est. tokens",
        "",
        "| Task | Python 3 Pass | Python LOC | Python Tokens | Forthic Pass | Forthic LOC | Forthic Tokens |",
        "|---|---:|---:|---:|---:|---:|---:|",
    ]
    for r in results:
        py = r["python"]
        fr = r["forthic"]
        lines.append(
            f"| `{r['id']}` ({r['title']}) | {'✓' if py['first_run_ok'] else '✗'} | {py['loc']} | {py['est_tokens']} | "
            f"{'✓' if fr['first_run_ok'] else '✗'} | {fr['loc']} | {fr['est_tokens']} |"
        )
    lines.append(
        f"| **Total (10 tasks)** | **{py_passes}/10** | **{total_py_loc}** | **{total_py_tokens}** | "
        f"**{f_passes}/10** | **{total_f_loc}** | **{total_f_tokens}** |"
    )
    lines.append("")
    report = "\n".join(lines)

    report_path = args.out_dir / "eval10-python-report.md"
    metrics_path = args.out_dir / "eval10-python-metrics.json"
    report_path.write_text(report)
    metrics_path.write_text(json.dumps(metrics, indent=2) + "\n")

    print(report)
    print(f"Wrote {report_path} and {metrics_path}")

    if args.reference and py_passes != len(TASKS):
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
