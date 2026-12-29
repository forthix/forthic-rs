# Forthic Rust Runtime (`forthic-rs`) & `forthix` CLI

Canonical reference implementation of **Forthic v1.0** and **`forthix`** — a small, verifiable concatenative language, static capability verifier, Linux `Landlock` runner, and MCP server for coding agents.

* **Website:** [forthix.com](https://forthix.com)
* **Paper:** [Agentic Composition](https://forthix.com/papers/agentic-composition)
* **Benchmarks:** [forthix.com/benchmarks](https://forthix.com/benchmarks)
* **Language Spec:** [FORTHIC-V1-SPEC.md](./FORTHIC-V1-SPEC.md) · [docs/WORDS.md](./docs/WORDS.md)

## Install `forthix`

`forthix` is a single static binary — 100% offline-first, zero default telemetry, 0 `unsafe` blocks, BSD-2-Clause.

```bash
# Homebrew (macOS & Linux)
brew install forthix/tap/forthix

# Build from source
cargo install --git https://github.com/forthix/forthic-rs --tag v1.0.0-alpha.1 --features "cli,sandbox" --bin forthix
```

Prebuilt Linux (`x86_64`, `aarch64`) and macOS (`arm64`, `x86_64`) tarballs with `SHA256SUMS.txt` are published on [GitHub Releases](https://github.com/forthix/forthic-rs/releases).

## `forthix` CLI, REPL & MCP server

```bash
# Self-contained 2-second offline proof (policy check, Landlock block, dry-run)
forthix demo

# Scaffold a safe default .forthix/policy.toml in the current workspace
forthix init

# Launch the interactive Landlock-confined REPL (policy-masked Tab completion, /try, /save)
forthix

# Run inline Forthic (auto-discovers .forthix/policy.toml and .forthix/words.sqlite)
forthix run "fs.RECENT"

# Save a verified workflow as a reusable named word and replay it in milliseconds
forthix run --save RECENT-NOTES "fs.RECENT"
forthix run "RECENT-NOTES"

# Static pre-flight verification or dry-run plan preview (0 disk mutations)
forthix verify workflow.forthic
forthix plan workflow.forthic

# Zero-flag drop-in stdio JSON-RPC 2.0 MCP server
# Exposes forthix_status, forthix_vocab, forthix_verify, and forthix_run
claude mcp add forthix -- forthix mcp
```

## Rust library quick start

```rust
use forthic::prelude::*;

fn main() -> Result<(), ForthicError> {
    let mut interp = Interpreter::standard("America/Los_Angeles");
    interp.run("[ 1 2 3 4 5 ] ( 2 * ) MAP SUM")?;
    let result = interp.stack_pop()?;
    assert_eq!(result, ForthicValue::Int(30));
    Ok(())
}
```

The core interpreter is deliberately **synchronous** — words execute on the calling thread with no async runtime required. Async lives only at optional transport edges (such as the `jsonrpc` feature).

## Language highlights (Forthic v1.0)

* **Three-delimiter grammar**: `[ ... ]` arrays, `{ .k v ... }` record literals, and `( ... )` statically compiled code blocks with automatic lexical `.vars` capture
* **Lexical variables**: `value .name STORE` and `.name LOAD` (no declaration boilerplate)
* **Unified path lenses**: `container path GET`, `container path value SET`, and `container path DEL` supporting dot/jq paths (`.users[].email`) and path arrays (`["a.b" 0 "name"]`)
* **Explicit conversions, `TYPE-OF` & `?` predicates**: `TO-JSON` (`{ .pretty true } ~>`) / `FROM-JSON`, `TO-STRING` (`{ .digits n } ~>`), `TO-INT`, `TO-FLOAT`, `TO-DATE`, `TO-DATETIME`, polymorphic `COUNT` & `CONTAINS?` (arrays/records/strings), `TYPE-OF`, and `?`-suffixed predicates (`EMPTY?`, `ANY?`, `ALL?`, `OK?`, `ERROR?`)
* **Categorical data shapes**: `FILTER`, `MAP`, `EACH`, `ZIP`, `GROUP-BY`, `INDEX-BY`, `JOIN-BY`, `MERGE-BY`, `GLUE`, `REDUCE`, `FLATTEN`
* **Static capability verification & sandboxing**: compile-before-run (`Interpreter::compile`), `# requires:` headers with mandatory `module.WORD` prefixes, `verify(&program, &policy)` with lethal-trifecta checks, and Linux `Landlock` enforcement (`enforce_capabilities`)
* **Error handling as data**: `( ... ) TRY` yields `{ .ok value }` or `{ .error { ... } }`; `UNWRAP` (with optional `{ .default val } ~>`)

## Benchmarks & Eval Suite

```bash
# Reproducible offline V1–V4 benchmark harness (Forthic v1.0 vs. Python 3 baseline)
cargo run --features "cli,sandbox" --bin forthix-bench -- --trials 5

# 10-task Forthic v1.0 eval suite (offline reference gate or --live LLM evaluation)
cargo run --features "cli,sandbox" --bin forthix-eval -- --reference
```

## Standard library modules

See [docs/WORDS.md](./docs/WORDS.md) for the generated word reference across `core`, `array`, `record`, `string`, `math`, `boolean`, `datetime`, and `json`.

## JSON-RPC server

The optional `jsonrpc` cargo feature adds a hardened HTTP JSON-RPC 2.0 server:

```bash
cargo run --features jsonrpc --bin forthic-jsonrpc -- --port 8765
# forthic-jsonrpc [--port 8765] [--host 127.0.0.1] [--token SECRET]
```

## Development

```bash
cargo test --all-features
cargo fmt --check
cargo clippy --all-features --all-targets -- -D warnings
```

## License

BSD-2-Clause (see [LICENSE](./LICENSE))
