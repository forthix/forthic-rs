# Forthic v1.0 (`forthic-rs`) & `forthix` CLI — Agent Instructions

Canonical reference implementation of **Forthic v1.0** and the **`forthix`** CLI / MCP runner.  
Full technical architecture & wordset spec: [FORTHIC-V1-SPEC.md](./FORTHIC-V1-SPEC.md).

---

## 1. Building `forthic-rs` & `fxsh` (Engineering Rules)

- **North Star:** *"Nothing missing, nothing extra"* — LLM-first, cross-model reliable, statically verifiable, and grounded in applied category theory (Deck 25).
- **Reference transition:** `forthic-ts` may be consulted as a historical reference, **but `forthic-rs` is the canonical Forthic v1.0 reference** and deliberately breaks with `forthic-ts` where LLM ergonomics, categorical soundness, or static verifiability demand it.
- **Do NOT re-introduce cut `forthic-ts` features:**
  - No `VARIABLES`, `!`, `@`, `REC@`, `<REC!`, `JQ@`, `JQ!`, `JQ-DEL`, `DELETE`, `LENGTH`, `STR-LENGTH`, `ANY`, `ALL`, `IF-RUN`, `DEFAULT-RUN`, `GREP`, `SED`, `CUT`, `/N`, `/T`.
  - No executable `USE-MODULES` or user-space `MODULE` / `END-MODULE` (host capability modules are immutable; saved `.forthic` scripts use static `# requires:` headers).
  - No Lisp-style code-as-data metaprogramming (`>LITERAL`, `CODE>`, `>CODE`, `GENSYM`, `INTERPOLATE-CODE`, `CLOSURE`, `CLOSURE-CODE`, or arbitrary runtime string `RUN`).
- **Keep the core interpreter synchronous:** Never async-color core word execution. Keep optional `jsonrpc` (and future `fxsh mcp`) cleanly isolated behind feature flags / host modules.
- **Day-1 `Word` Trait & Hooks (never bolt on later):**
  1. `signature() -> StackEffect` (structured, gradual domain → codomain types)
  2. `capabilities() -> CapabilitySet` (typed `Capability` enum: `FsRead`, `FsWrite`, `Net`, `LlmAsk`, `ProcessExec`, `Meta`, `Custom`)
  3. `properties() -> WordProperties` (`pure`, `idempotent`, `lossy`, optional `inverse_word`/dropped-state note, extensible `tags: BTreeSet<String>`)
  4. `lifting() -> LiftingMeta` (resonant description, 2–3 canonical examples, module-level 4-line flow pattern)
  - Maintain `TraceSink`, `PolicyHook` (`Allow | Deny | RequireApproval`), and `ExecContext` (`ExecLimits` + `dry_run: bool`).
- **Verification:** Run `cargo test --all-features` after changes; keep all unit, integration, and doc tests green.
- **Public Repo Hygiene (STRICT):** `forthic-rs` is a **public open-source repository**. Keep every committed file and commit message strictly technical and user-facing:
  - **NEVER** commit commercial/GTM strategy, `forthix.com` monetization notes, YouTube/LinkedIn content hooks, personal `/home/...` paths, or employer names into this repo.
  - Keep micro-commit messages concise and technical (*Before → After* user capability unlocked is great—no content-marketing hooks or business strategy).
  - Never commit `TODAY.md` (gitignored for local workspace use). Any private content hooks, `forthix.com` strategy threads, or sprint logs belong strictly in the private `~/Notes` vault (`~/Notes/views/forthic-v1-unlocks.md`).

---

## 2. Writing Forthic v1.0 (Thin-Region Lifting Primer)

Forthic is a left-to-right, concatenative dataflow language (`data  word1  word2`). Follow these idioms strictly:

1. **Delimiters & Variables (`[ ]` array, `{ }` record, `( )` static code block; dot-symbol `STORE`/`LOAD`):**
   ```forthic
   "active" .status STORE
   users ( "status" GET .status LOAD == ) FILTER
   ```
   Static token blocks (`( ... )`) nest cleanly without quote-escaping and automatically capture the enclosing lexical `.vars` frame. (No `VARIABLES`, `!`, `@`, or decorative parens.)
2. **Unified Record & JSON Path Lenses (`GET`, `SET`, `DEL` — uniform `container path` order):**
   ```forthic
   user "name" GET
   resp ".users[].email" GET
   user "role" "admin" SET
   user "temp" DEL
   rec ["a.b" 0 "name"] GET   # path array for literal dots or dynamic keys (works on GET/SET/DEL)
   ```
3. **Explicit `TO-` / `FROM-` conversions & `?` predicates:**
   - Conversions: `TO-STRING`, `TO-JSON`, `FROM-JSON`, `TO-INT`, `TO-FLOAT`, `TO-DATE`, `DATE-TO-STRING`, `TO-ENTRIES`, `FROM-ENTRIES`.
   - Predicates always end in `?`: `HAS-KEY?`, `EMPTY?`, `ANY?`, `ALL?`, `CONTAINS?`, `OK?`, `ERROR?`, `ARRAY?`, `RECORD?`, `STRING?`, `NUMBER?`, `NULL?`.
4. **Mandatory module prefixes for all non-core words:**
   - Always write `git.LOG`, `fs.LIST`, `fs.READ`, `fs.WRITE`, `llm.ASK`, `gmail.SEND`—never unprefixed external words.
   - Saved scripts declare dependencies in a static header: `# requires: git, fs, llm`.
   - User-defined words live in user scope and may use simple prefixes: `: triage.WEEKLY ... ;`.
5. **Deck 25 Data Shapes (prefer these over manual loops or stack gymnastics):**
   - `FILTER` (equalizer), `MAP` (functor), `EACH` (side effects), `ZIP` (product), `GROUP-BY` (fibers — accepts field name or block), `INDEX-BY` (unique 1-to-1 fiber / collision check), `JOIN-BY` (pullback), `MERGE-BY` (pushout), `GLUE` (strict sheaf merge — errors on overlapping key conflict), `REDUCE`, `FLATTEN`, `COUNT` (polymorphic on arrays/strings/records).

### Canonical 4-Line Flow Pattern (Hero Workflow Example)
```forthic
# requires: git, github, fs, llm
14 DAYS AGO git.LOG                                    .commits STORE
"forthic/forthic-rs" "open" github.ISSUES              .issues  STORE
.commits LOAD .issues LOAD  "label" JOIN-BY            .joined  STORE
.joined LOAD "Draft release notes & highlight open risks" llm.ASK  "reports/release-brief.md" fs.WRITE
```

## Using `forthix` MCP & Suggesting Reusable Words
- **Forthix-First Rule:** Route every bounded file, JSON, data, and git operation through `forthix` MCP (`forthix_vocab` → `forthix_verify` → `forthix_run`) whenever `.forthix/policy.toml` and current host words support it.
- **Log Missing Words/Modules:** Whenever you must fall back to Bash/Python/other tools because a Forthic word or module does not exist yet, note the missing `module.WORD` candidate as a TODO (so real agent usage steadily moves 100% of system interactions through Forthic).
- Proactively suggest defining and saving a reusable Forthic word whenever a workflow repeats or looks useful beyond the current session.
