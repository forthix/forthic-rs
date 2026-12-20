#!/usr/bin/env python3
"""Steel-manned Python 3 baseline for Forthic v1.0 V1 & V3 benchmarks.

Written cleanly and idiomatically using only the Python standard library.
Section markers (`# SECTION: ...`) allow `forthix-bench` to report exact
per-variation LOC (shared helpers + V1 only, or shared helpers + V3 only)
without counting CLI glue or the container-only `.git` fallback.
"""

# SECTION: SHARED
from collections import defaultdict
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import shutil
import subprocess
import sys


def derive_label(subject: str, files: list[str]) -> str:
    if ":" in subject:
        prefix = subject.split(":", 1)[0].strip().rstrip("!")
        if "(" in prefix and ")" in prefix:
            scope = prefix[prefix.find("(") + 1 : prefix.rfind(")")].strip()
            if scope:
                return scope.lower()
        if prefix and all(c.isalnum() or c in "-_" for c in prefix):
            return prefix.lower()
    if files:
        seg = files[0].split("/")[0]
        if seg:
            return seg.lower()
    return "general"


def load_git_commits(repo_dir: Path, days: int = 14) -> list[dict]:
    if shutil.which("git") is None:
        return _load_git_commits_pure_python(repo_dir)
    since = (datetime.now(timezone.utc) - timedelta(days=days)).isoformat()
    delim = "---PY-GIT-COMMIT---"
    out = subprocess.check_output(
        [
            "git",
            "-C",
            str(repo_dir),
            "log",
            f"--since={since}",
            "--name-only",
            f"--format={delim}%n%H%n%an%n%aI%n%s",
        ],
        text=True,
    )
    commits = []
    for chunk in out.split(delim):
        lines = [ln.strip() for ln in chunk.strip().splitlines()]
        if not lines or not lines[0]:
            continue
        files = [ln for ln in lines[4:] if ln]
        subject = lines[3] if len(lines) > 3 else ""
        commits.append(
            {
                "hash": lines[0],
                "author": lines[1] if len(lines) > 1 else "",
                "date": lines[2] if len(lines) > 2 else "",
                "subject": subject,
                "label": derive_label(subject, files),
                "files": files,
            }
        )
    return commits


def load_open_issues(fixture_path: Path) -> list[dict]:
    raw = json.loads(fixture_path.read_text(encoding="utf-8"))
    issues = []
    for item in raw:
        if "pull_request" in item or item.get("state", "open").lower() != "open":
            continue
        labels = [
            (lb["name"] if isinstance(lb, dict) else str(lb)).lower()
            for lb in item.get("labels", [])
        ]
        primary = item.get("label") or (labels[0] if labels else "general")
        issues.append(
            {
                "number": item.get("number", 0),
                "title": item.get("title", ""),
                "state": item.get("state", "open"),
                "author": item.get("user", {}).get("login", ""),
                "label": str(primary).lower(),
                "labels": labels,
                "body": item.get("body", ""),
            }
        )
    return issues


def join_by_label(commits: list[dict], issues: list[dict]) -> dict[str, dict]:
    left = defaultdict(list)
    right = defaultdict(list)
    for c in commits:
        left[c["label"]].append(c)
    for i in issues:
        right[i["label"]].append(i)
    return {
        k: {"left": left[k], "right": right[k]}
        for k in left.keys() & right.keys()
    }


# SECTION: V1
def run_v1(repo_dir: Path, fixture_path: Path, out_file: Path) -> None:
    commits = load_git_commits(repo_dir, days=14)
    issues = load_open_issues(fixture_path)
    joined = join_by_label(commits, issues)
    payload = json.dumps(joined)
    prompt = "Draft release notes & highlight open risks"
    brief = (
        f"# Release Brief\n\nPrompt: {prompt}\n"
        f"Analyzed: {len(joined)} group(s)\n\n```json\n{payload}\n```\n"
    )
    out_file.parent.mkdir(parents=True, exist_ok=True)
    out_file.write_text(brief, encoding="utf-8")


# SECTION: V3
def run_v3(repo_dir: Path, fixture_path: Path, out_file: Path) -> None:
    commits = load_git_commits(repo_dir, days=14)
    issues = [
        i
        for i in load_open_issues(fixture_path)
        if "priority:high" in i["labels"]
    ]
    joined = join_by_label(commits, issues)
    meta = {"mode": "v3-twist", "filter": "priority:high"}
    report = {"summary": meta, "groups": joined}
    out_file.parent.mkdir(parents=True, exist_ok=True)
    out_file.write_text(json.dumps(report, indent=2), encoding="utf-8")


# SECTION: CONTAINER_FALLBACK
def _load_git_commits_pure_python(repo_dir: Path) -> list[dict]:
    """Read loose `.git` commit objects using stdlib `zlib` when `git` is absent
    (e.g., inside minimal `python:3.12-slim` containers)."""
    import zlib

    git_dir = repo_dir / ".git"
    head = (git_dir / "HEAD").read_text(encoding="utf-8").strip()
    sha = (
        (git_dir / head[5:]).read_text(encoding="utf-8").strip()
        if head.startswith("ref: ")
        else head
    )
    commits = []
    while sha:
        raw = zlib.decompress((git_dir / "objects" / sha[:2] / sha[2:]).read_bytes())
        body = raw.split(b"\x00", 1)[1].decode("utf-8", errors="replace")
        header, _, message = body.partition("\n\n")
        parent = ""
        author = ""
        for line in header.splitlines():
            if line.startswith("parent "):
                parent = line.split()[1]
            elif line.startswith("author "):
                author = line[7:].split("<", 1)[0].strip()
        subject = message.splitlines()[0].strip() if message else ""
        commits.append(
            {
                "hash": sha,
                "author": author,
                "date": "",
                "subject": subject,
                "label": derive_label(subject, []),
                "files": [],
            }
        )
        sha = parent
    return commits


# SECTION: CLI
def main() -> int:
    if len(sys.argv) != 5 or sys.argv[1] not in ("v1", "v3"):
        print("Usage: python_baseline.py <v1|v3> <repo_dir> <fixture_json> <out_file>", file=sys.stderr)
        return 2
    mode, repo_s, fixture_s, out_s = sys.argv[1:]
    if mode == "v1":
        run_v1(Path(repo_s), Path(fixture_s), Path(out_s))
    else:
        run_v3(Path(repo_s), Path(fixture_s), Path(out_s))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
