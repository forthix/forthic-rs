# Release Audit Demo — Compose → Verify → Save → Compose

A self-contained workspace demonstrating how a verified Forthic workflow saved as a named word in `.forthix/words.sqlite` becomes immediately discoverable (`forthix vocab` / `forthix_vocab`), replayable in `< 15 ms` with `0` plumbing tokens, and composable in follow-up turns under Linux `Landlock`.

## Setup

Initialize the clean local git workspace (with 6 commits and 10 sample issues in `fixtures/issues.json`):

```bash
./setup.sh
cd workspace
export FORTHIC_GITHUB_FIXTURE="$PWD/fixtures/issues.json"
```

Register `forthix` with Claude Code (zero flags required — auto-discovers `.forthix/policy.toml` and `.forthix/words.sqlite`):

```bash
claude mcp add forthix -- forthix mcp
```

Or run the exact same steps directly from the CLI below.

---

## Step 1 — Cold Release Audit & Save `RELEASE-AUDIT`

Join the last 14 days of git commits with the open issues, draft a release audit report into `reports/release-audit.md`, and save the verified pipeline as the reusable word `RELEASE-AUDIT`:

```bash
forthix run \
  --save RELEASE-AUDIT \
  --intent "Join 14 days of git commits with open issues and return matched audit records" \
  '# requires: git, github, fs, llm
   14 DAYS AGO git.LOG                                    .commits STORE
   "example/release-demo" "open" github.ISSUES            .issues  STORE
   .commits LOAD .issues LOAD  .label JOIN-BY             .joined  STORE
   .joined LOAD "Draft release audit & highlight risks" llm.ASK "reports/release-audit.md" fs.WRITE
   "fixtures/issues.json" fs.READ FROM-JSON'
```

*(In MCP, call `forthix_run` with the same `code`, `intent`, and `"save_name": "RELEASE-AUDIT"`.)*

Inspect `forthix vocab` — `RELEASE-AUDIT` now appears under `[saved]` with its static capability union `V(RELEASE-AUDIT)`:

```bash
forthix vocab
```

---

## Step 2 — Instant `< 15 ms` / `0`-Token Replay

Replay `RELEASE-AUDIT` directly by name (or by `intent` in MCP):

```bash
forthix run "RELEASE-AUDIT"
```

---

## Step 3 — Compose a 2-Line Follow-Up on Top of `RELEASE-AUDIT`

Because `.forthix/words.sqlite` is automatically preloaded into `forthix verify`, `forthix plan`, `forthix run`, `forthix mcp`, and the bare `forthix` REPL, you can compose new queries directly on top of `RELEASE-AUDIT` — still statically verified and confined by `Landlock`:

```bash
forthix run 'RELEASE-AUDIT ( .priority GET "P0" == ) FILTER .owner GROUP-BY'
```

This filters the audit issues down to `P0` blockers and groups them by `.owner` in a single line without rewriting or re-explaining the underlying git/GitHub/report pipeline.
