# Forthic Rust Runtime (`forthic-rs`) & `forthix` CLI

Canonical reference implementation of **Forthic v1.0** — a stack-based, concatenative dataflow language with static capability verification, Linux `Landlock` sandboxing, and the `forthix` CLI / MCP runner.

Full language & architecture specification: [FORTHIC-V1-SPEC.md](./FORTHIC-V1-SPEC.md).

## Quick start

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

## `forthix` CLI & MCP server

Enable the `cli` feature (which includes Linux `Landlock` sandboxing and the local SQLite saved-word store) for the **compose → verify → define / save → publish** workflow:

```bash
# Static pre-flight verification against a TOML policy
cargo run --features cli --bin forthix -- verify workflow.forthic --policy policy.toml

# Dry-run plan preview (0 disk mutations)
cargo run --features cli --bin forthix -- plan workflow.forthic --policy policy.toml

# Verify -> Linux Landlock -> Execute -> Per-Run Receipt (+ optional saved word/workflow)
cargo run --features cli --bin forthix -- run workflow.forthic --policy policy.toml \
  --store .forthix/words.sqlite --intent "Weekly release briefing"

# Self-contained offline V1–V4 demo
cargo run --features cli --bin forthix -- demo

# Zero-flag drop-in stdio JSON-RPC 2.0 MCP server (exposes forthix_vocab, forthix_verify, forthix_run)
# Defaults to .forthix/policy.toml (or safe workspace policy) and .forthix/words.sqlite
claude mcp add forthix -- forthix mcp
```

## Benchmarks & Eval Suite

```bash
# Reproducible offline V1–V4 benchmark harness (Forthic v1.0 vs. Python 3 baseline)
cargo run --features cli --bin forthix-bench -- --trials 5

# 10-task Forthic v1.0 eval suite (offline reference gate or --live Pass@1 / Pass@2)
cargo run --features cli --bin forthix-eval -- --reference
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
