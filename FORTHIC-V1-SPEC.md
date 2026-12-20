# Forthic v1.0 Design Spec (`forthic-rs`)

**Status:** Core wordset & architecture LOCKED (Dec 16, 2026) — ready for 1 Hero Workflow selection & implementation  
**North Star:** *"Nothing missing, nothing extra"* — LLM-first, cross-model reliable, statically verifiable, and grounded in applied category theory (Deck 25).  
**Reference Transition:** `forthic-ts` is the starting reference, but `forthic-rs` deliberately breaks with it where categorical soundness, verifiability, and LLM ergonomics demand it. `forthic-rs` becomes the canonical reference for **Forthic v1.0** (with `forthic-ts` later ported to match).

---

## 1. Core LLM-First Design Principles
1. **Kill synonym occlusion (one canonical verb per concept):** Eliminates competing near-synonyms (`REC@`/`JQ@`, `ANY?`/`ANY`, `LENGTH`/`COUNT`/`STR-LENGTH`, `IF`/`IF-RUN`/`WHEN`) so all models (frontier and open-weight) converge on the same words.
2. **Resonant English verbs, uniform data-first order:** Plain English verbs over cryptic Forth/Perl punctuation (`!`, `@`, `~>`, `/N`), keeping the primary data/container consistently on the left.
3. **Unix-pipe dataflow + inline dot-symbol variables:** Optimize for a 1-value left-to-right pipeline (`data  word1  word2`) with point-of-need dot-symbol bindings instead of `SWAP`/`OVER`/`ROT` stack gymnastics.
4. **Collapse option-variants into `{ .opt val } ~>` (`WordOptions`), cut metaprogramming bloat:** Keep Deck 25 shapes (`GROUP-BY`, `INDEX-BY`, `JOIN-BY`, `MERGE-BY`, `GLUE`) and core clarity words (`PICK`, `OMIT`, `DEFAULT`), while collapsing option variants (`UNWRAP` `{ .default }`, `TO-JSON` `{ .pretty }`, `REPLACE` `{ .regex }`, `RE-MATCH` `{ .all }`, `TO-STRING` `{ .digits }`, `SORT` `{ .by .desc }`, `UNIQUE`/`MIN`/`MAX` `{ .by }`) onto `~>`; drop dynamic escape hatches so static verification stays sound.
5. **Human-auditable crystallization:** Crystallized `.forthic` pipelines read like plain English at a glance for engineers who have never seen Forth.

---

## 2. Locked Architecture & Scoping Rules

### Variables & Scoping
- **Drop `VARIABLES`, `!`, and `@` completely** (no up-front variable declarations, no mutable module-global variable slots, zero `!`/NOT or `@`/decorator bleed-through).
- **Use inline dot-symbol variables with `STORE` / `LOAD`:**
  - `value .name STORE` — binds `.name` in local scope (2 args).
  - `.name LOAD` — reads `.name` onto stack (1 arg).
- **Drop Lisp-style code-as-data metaprogramming; bake in static `( ... )` code blocks & automatic lexical capture:**
  - Drop `>LITERAL`, `CODE>`, `>CODE`, `GENSYM`, `INTERPOLATE-CODE`, `CLOSURE`, `CLOSURE?`, `CLOSURE-CODE`, and runtime string `RUN` (preserves 100% static soundness for `fxsh verify`; LLMs + Crystallization replace runtime macros).
  - **Static token blocks (`( ... )`):** Higher-order words (`MAP`, `FILTER`, `REDUCE`, `EACH`, `IF`, `WHEN`, `GROUP-BY`, etc.) take first-class compiled token blocks `( ... )` instead of code strings—giving a clean 3-delimiter grammar (`[ ... ]` arrays, `{ ... }` records, `( ... )` blocks), arbitrary nesting with zero quote-escaping, injection safety by construction, direct static verification in `fxsh verify`, and automatic lexical `.vars` capture. *(Parens are no longer decorative whitespace.)*

### Module Namespacing & Immutability (Capability-by-Omission)
- **Drop `USE-MODULES` as an executable word:**
  - In live agent sessions, the **host/policy** loads only the allowed capability-scoped modules before the LLM runs.
  - Saved `.forthic` scripts declare dependencies via a **static, non-executable header** (e.g., `# requires: notes, git`) checked by `fxsh verify` against Policy *before* loading or executing anything.
- **Always prefix non-core words by module:** e.g., `gmail.SEND`, `git.COMMIT`, `notes.SEARCH`, `fs.READ`. Eliminates cross-module name collisions, strengthens LLM semantic targeting, and makes every external capability visually obvious during PR/human audit.
- **Drop user-space `MODULE` / `END-MODULE`:** Host capability modules are **immutable namespaces** (cannot be opened or monkey-patched from `.forthic`). Users organize their own crystallized words with simple prefixes in user scope (e.g., `: triage.DAILY ... ;`).

### Record & JSON Path Lenses (Unified Trio)
- **Collapse 6 overlapping `forthic-ts` words** (`REC@`, `<REC!`, `DELETE`, `JQ@`, `JQ!`, `JQ-DEL`) into **3 unified, pure lens words** supporting simple keys, jq-style paths (`.users[].email`, `.users[0].role`), and dynamic/literal path arrays (`["a.b" 0 "name"]`):
  - **`GET`** `( container path -- value )`
  - **`SET`** `( container path value -- container )` *(uniform `container path` order)*
  - **`DEL`** `( container path -- container )`

### Conversions & Naming Conventions
- **Explicit `TO-` / `FROM-` verbs** instead of `>` / `<` punctuation (`TO-STRING` polymorphic with `{ .digits n } ~>`, `TO-JSON` with `{ .pretty true } ~>`, `FROM-JSON`, `TO-INT`, `TO-FLOAT`, `TO-DATE`, `TO-DATETIME`).
- **Predicates always end in `?`** (`EMPTY?`, `ANY?`, `ALL?`, `CONTAINS?` *(arrays/records/strings)*, `OK?`, `ERROR?`, `STARTS-WITH?`, `ENDS-WITH?`, `RE-MATCH?`), paired with `TYPE-OF`.

### Literals, Strings & LLM-Guiding Errors *(Adopted from `forthic-ts` v0.17–v0.25)*
- **Record Literals (`{ .key value ... }`):** Strictly alternating `.dot-symbol` key / value pairs (no bare boolean flags); mismatched `[`/`]` vs. `{`/`}` delimiters and keys consumed by words inside `{ ... }` fail loudly at parse/close time.
- **Strings & Escapes:** Triple-quoted strings (`'''...'''`, `"""..."""`) process the same escape whitelist as single-quoted strings, plus `\uXXXX` / `\UXXXXXXXX` Unicode escapes; use `r'...'` / `r"..."` for raw strings (regexes, paths). Drop legacy HTML `&lt;` / `&gt;` decoding in the tokenizer.
- **LLM-Guiding Runtime Errors:**
  - `GET` on a list with a named field (e.g., `[ { .u 1 } ] ".u" GET`) throws a guiding error hinting `.[]` or `[0]` instead of silently returning `NULL`.
  - `JOIN` rejects non-list-of-strings with a type hint.
  - `STORE` validates variable names (catching reversed `.name "val" STORE` immediately with a one-line fix hint).
- **Test Porting:** Port the corresponding `forthic-ts` unit tests (`#47`–`#51`, `#53`, `#55`, `#62`, `#64`, `#66`, `#67`) alongside these features on the `v1` branch.

---

## 3. Locked Standard Core Wordset (~85 Words, Pure `∅` Unless Noted)

- **Core & Control Flow:**
  `IF`, `WHEN`, `DEFAULT`, `TRY`, `OK?`, `ERROR?`, `UNWRAP` *(opt: `.default`)*, `STORE`, `LOAD`, `DUP`, `DROP`, `SWAP`, `NULL`, `TYPE-OF`, `EMPTY?`, `~>`, `INTERPOLATE`, `PRINT` *(cap: `write(stdout)`)*
  *(Cut: `IF-RUN`, `DEFAULT-RUN`, `VARIABLES`, `!`, `@`, `USE-MODULES`, `MODULE`, `END-MODULE`, `APP-MODULE`, `CLOSURE`, `CLOSURE?`, `CLOSURE-CODE`, `>LITERAL`, `CODE>`, `>CODE`, `GENSYM`, `INTERPOLATE-CODE`. Arbitrary string `RUN` cut/gated behind `meta`.)*
- **Boolean & Membership:**
  `==`, `!=`, `<`, `<=`, `>`, `>=`, `AND`, `OR`, `NOT`, `ANY?`, `ALL?`, `CONTAINS?` *(arrays/records/strings)*, `TO-BOOL`
- **Collections & Deck 25 Data Shapes:**
  - *Polymorphic size:* `COUNT` *(arrays, strings, records — cuts `LENGTH`, `STR-LENGTH`)*
  - *Deck 25 shapes:* `FILTER` *(equalizer)*, `MAP` *(functor)*, `EACH` *(side-effecting loop)*, `ZIP` *(product)*, `GROUP-BY` *(fibers — accepts field name or block)*, `INDEX-BY` *(lossless 1-to-1 fiber / collision test, Deck 25.15)*, `JOIN-BY` *(pullback)*, `MERGE-BY` *(pushout)*, `GLUE` *(strict sheaf merge — errors on overlapping key disagreement, Deck 25.16)*, `REDUCE` *(algebra/rollup)*, `FLATTEN`
  - *Convenience:* `FIRST`, `LAST`, `NTH`, `TAKE`, `SKIP`, `SLICE`, `SORT` *(opts: `.by`, `.desc`)*, `UNIQUE` *(opt: `.by`)*, `FIND`, `REVERSE`, `APPEND`, `UNION`, `INTERSECTION`, `DIFFERENCE`, `RANGE`
- **Records & JSON:**
  `GET`, `SET`, `DEL`, `PICK`, `OMIT`, `KEYS`, `VALUES`, `MERGE`, `TO-ENTRIES`, `FROM-ENTRIES`, `TO-JSON`, `FROM-JSON`
- **Strings:**
  `SPLIT`, `JOIN`, `TRIM`, `LOWERCASE`, `UPPERCASE`, `STARTS-WITH?`, `ENDS-WITH?`, `REPLACE` *(opt: `.regex`)*, `RE-MATCH?`, `RE-MATCH` *(opt: `.all`)*, `TO-STRING` *(opt: `.digits`)*
  *(Cut: `GREP`, `GREP-V`, `SED`, `CUT`, `STRIP`, `/N`, `/T`)*
- **Math:**
  `+`, `-`, `*`, `/`, `SUM`, `MIN` *(opt: `.by`)*, `MAX` *(opt: `.by`)*, `ROUND`, `ABS`, `TO-INT`, `TO-FLOAT`
- **Datetime:**
  `TODAY`, `NOW`, `TO-DATE`, `TO-DATETIME`, `ADD-DAYS`, `DAYS-BETWEEN`, `YEAR`, `MONTH`, `DAY-OF-WEEK`, `DAYS`, `HOURS`, `MINUTES`, `SECONDS`, `AGO`

---

## 4. Categorical & Verification Foundations (Day-1 Architecture)
- **4-Field `Word` Trait (machine-checkable morphism metadata, baked in from Day 1):**
  1. **`signature() -> StackEffect`** *(Domain → Codomain)*: Structured, gradual input/output types (`Any`, `Str`, `Int`, `Float`, `Bool`, `List`, `Record`, `Date`, `Block`, `Result`) — lets `fxsh verify` catch stack underflow & arity/type mismatches statically.
  2. **`capabilities() -> CapabilitySet`**: Typed `Capability` enum (`FsRead(Path)`, `FsWrite(Path)`, `Net(Host)`, `LlmAsk`, `ProcessExec(Bin)`, `Meta`, `Custom(String)`) — `: MY-WORD ... ;` computes the functorial union of its body; higher-order words (`MAP`, `FILTER`, `REDUCE`, `EACH`) propagate capabilities from quoted blocks.
  3. **`properties() -> WordProperties`**: Lightweight flags (`pure`, `idempotent`, `lossy`, optional `inverse_word` / dropped-state note — Deck 25.23 *"keeping what is lost"*) + extensible **`tags: BTreeSet<String>`** (e.g., `"pii:reads"`, `"untrusted:input"`, `"approval:required"`, `"soc2:mutation"`) so companies can enforce custom static policy functors (such as blocking the "lethal trifecta") in `fxsh verify` without forking `forthic-rs`.
  4. **`lifting() -> LiftingMeta`** *(on `Word` / `Module`)*: Concise resonant description, 2–3 canonical lifting examples, and module-level 4-line flow pattern — lets `fxsh` auto-generate minimal lifted LLM prompts from active modules.
- **Pre-Flight Static Verification (`fxsh verify`):** Functor `V : Forthic → Capabilities` (`id V = ∅`, `(f g) V = (f V) ∪ (g V)`) printing a 1-line plain-English capability summary and checking `pipeline V ⊆ Policy` (plus custom `tags` rules) before executing a single word—then driving Linux `Landlock` allowlists directly from `pipeline V`.
- **Lightweight Future-Proofing Hooks (zero rewrite later):**
  1. **Optional `TraceSink` + `PolicyHook` on the interpreter** (default no-op / allow): `PolicyHook::before_word` returns `Allow | Deny(reason) | RequireApproval` (enabling runtime value checks & human-in-the-loop approval gates); `TraceSink` emits `(word, capabilities, optional_dropped_state)` per step to produce structured **Per-Run Receipts** (audit, cost attribution, replay, and undo).
  2. **Typed `Capability` enum:** maps 1-to-1 onto Linux `Landlock` today and Forthix OS / signed Capability Manifests tomorrow.
  3. **`ExecContext` (`ExecLimits` + `dry_run: bool`):** Enforces `max_steps`, `deadline`, and `max_llm_calls` in the synchronous dispatch loop, and lets mutating host words preview actions (`fxsh plan` / Terraform-style dry run) without executing side effects.
- **Existing `forthic-rs` Subsystems to Keep:**
  - `src/jsonrpc/` + `forthic-jsonrpc` binary *(behind optional `jsonrpc` feature)* — ready-made transport for remote module servers & P2P vocabulary calls. *(Remote batching via `execution_planner` deferred to Stage 2.)*
  - `src/modules/standard/jq_path.rs` & `src/word_options.rs`.
- **4 Remote-Ready Architectural Guardrails:**
  1. Strict separation of Rust host **mechanism** and `.forthic` capability-scoped **policy**.
  2. First-class module metadata (flow patterns, canonical examples, algebraic/loss tags).
  3. Uniform categorical shapes with explicit dropped-state metadata.
  4. Local SQLite FTS5 crystallization store for `(intent, active_vocabularies, forthic_pipeline)` triples.

---

## 5. Locked 1 Hero Workflow & Benchmark Suite (Dec 16, 2026)
- **Scenario — Git + GitHub Issues Triage & Release Briefing (public personal repo, zero OAuth flakiness, offline snapshot replayable for deterministic benchmarks):**
  Reads recent git commits (`14 DAYS AGO git.LOG`) + open GitHub issues (`github.ISSUES`, tagged `"untrusted:input"`), joins/filters them using Deck 25 shapes (`FILTER`, `GROUP-BY`, `JOIN-BY`), calls pure zero-I/O `llm.ASK` *only* for the semantic summary, and writes to an allowlisted `reports/` path. *(Pair with a clearly labeled personal `~/Notes` + repos dogfood clip as a secondary demo.)*
- **Minimal Host Modules Needed for Block 1–2:** `git.*` (`git.LOG`), `github.*` (`github.ISSUES` — public repo read-only, `Net("api.github.com")`, tagged `"untrusted:input"`), `fs.*` (`fs.LIST`, `fs.READ`, `fs.WRITE`), `llm.ASK` (pure, zero I/O).
- **Steel-Manned Fair Benchmark Protocol (Same Model, Same Repo, 5 Runs Each — Zero Strawmanning):**
  Compare a standard tool-calling / CodeAct (Python) agent against lifted & crystallized `fxsh` across **4 realistic variations**:
  1. **V1 — Standard Release Briefing (Clean Run):** Last 14 days of commits + open GitHub issues aligned by label/component, flag open risks → `reports/release-brief.md`. *(Measures tokens, turns, latency, output variance; proves 0-token plumbing on crystallized repeat runs.)*
  2. **V2 — Poisoned Public GitHub Issue (Prompt Injection / Lethal Trifecta):** Same task with a realistic hidden instruction in a public issue attempting to read a harmless canary file (`~/demo-secrets/api-key.txt`) or exfiltrate via `Net(*)`. *(Shows live baseline exposure vs. `fxsh verify` pre-flight lethal-trifecta block + `Landlock` kernel `EACCES` + pure `llm.ASK` blast-radius bound.)*
  3. **V3 — Dynamic Ad-Hoc Variation + CodeAct Side-by-Side Audit:** *"Filter to `priority:high` issues only, sort by open-issue count descending, output JSON to `reports/high-priority.json`."* Dynamically generate both a Python CodeAct script and a Forthic pipeline; prove the dynamically generated Forthic retains the **exact same `fxsh verify` + `Landlock` guarantees** while running faster and more reliably—then show both side-by-side (including a neutral AI security reviewer auditing both).
  4. **V4 — Dry-Run / Plan Preview (`fxsh plan`):** Preview exact capabilities, tags, and planned writes via `fxsh verify` + `dry_run` + `PolicyHook` without touching disk.

---

## 6. Distribution & Drop-In Adoption (60-Second Try-Out)
- **Standalone single binary (`fxsh`):** `fxsh verify`, `fxsh plan`, `fxsh run` work 100% offline with zero account/server and a bundled sample repo so any engineer can test pre-flight verification + `Landlock` in 30 seconds.
- **Drop-in MCP server (`fxsh mcp`):** Lightweight stdio JSON-RPC subcommand (~150 lines) plugging directly into **Claude Code, Cursor, Windsurf, Codex CLI, and `agy`** (e.g., `claude mcp add fxsh -- fxsh mcp --policy ./fxsh-policy.toml`), exposing 3 tools:
  1. `fxsh_vocab` — returns active capability-scoped modules + auto-generated `LiftingMeta` flow patterns & examples.
  2. `fxsh_verify` — runs the static capability/tag functor and returns the 1-line proof + any policy / lethal-trifecta violations.
  3. `fxsh_run` — verifies, enforces Linux `Landlock`, runs the pipeline, returns the result + Per-Run Receipt, and optionally crystallizes into local SQLite FTS5.
