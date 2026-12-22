# `forthix mcp` Drop-In Demo

Register `forthix` as a stdio JSON-RPC 2.0 MCP server in one command so any MCP-capable host agent gets static pre-flight verification, Linux `Landlock` sandboxing, structured Per-Run Receipts, and 0-token SQLite crystallization out of the box.

## 1. Build `forthix`

```bash
cargo build --release --features cli,sandbox --bin forthix
```

(Or ensure `forthix` is on your `$PATH`.)

## 2. Add to Your Agent Host (1-Line Drop-In)

### Claude Code
```bash
claude mcp add forthix -- forthix mcp --policy ./examples/mcp-demo/policy.toml --crystallize-db ./forthix.db
```

### Antigravity CLI (`agy`)
```bash
agy mcp add forthix -- forthix mcp --policy ./examples/mcp-demo/policy.toml --crystallize-db ./forthix.db
```

### Cursor / Windsurf (`mcp.json`)
```json
{
  "mcpServers": {
    "forthix": {
      "command": "forthix",
      "args": [
        "mcp",
        "--policy",
        "./examples/mcp-demo/policy.toml",
        "--crystallize-db",
        "./forthix.db"
      ]
    }
  }
}
```

## 3. Exposed MCP Tools

1. **`forthix_vocab`** — Returns policy-allowed host modules, the 6-line Forthic idioms header, all 8 operation-grouped core word sections, and the 4-line Hero flow pattern.
2. **`forthix_verify`** — Compiles and statically verifies a candidate Forthic v1.0 pipeline against `policy.toml` before executing a single word (returning `VERIFIED: ...` or `BLOCKED: ...` with actionable fix hints).
3. **`forthix_run`** — Verifies, enforces Linux `Landlock` on the execution thread, runs the pipeline (or replays a previously crystallized pipeline by `intent` with `0` plumbing tokens), and returns a structured Per-Run Receipt.

## 4. Verify End-to-End Locally

```bash
cargo test --features cli,sandbox --test forthix_mcp_test
```
