//! Path-scoped filesystem host module (6 orthogonal primitives + `fs.RECENT` prelude):
//!
//! - `fs.LS`     — structured directory listing (`{ .name, .path, .size, .mtime, .is_dir }`)
//! - `fs.RECENT` — composed prelude idiom for recently modified files (`fs.LS` sorted by `.mtime` desc)
//! - `fs.READ`   — read UTF-8 file text (with optional `{ .lines [start end] } ~>` 1-indexed slice)
//! - `fs.GREP`   — search text files under a directory (`{ .path, .line, .text }`)
//! - `fs.WRITE`  — write or append (`{ .append TRUE } ~>`) to an allowlisted path
//! - `fs.PATCH`  — exact single-match search-and-replace inside an allowlisted file
//! - `fs.RM`     — remove a file or directory (requires explicit `Capability::FsDelete`, `lossy: true`)
//! - `fs.LIST`   — backward-compatible flat path listing (prefer `fs.LS` / `fs.RECENT`)
//!
//! All paths are resolved relative to [`FsHostConfig::root`] and checked against
//! the configured read/write/delete allowlists via component-normalized prefix matching.
//! In `ExecContext::dry_run` mode, `fs.WRITE`, `fs.PATCH`, and `fs.RM` record their
//! planned mutation in [`crate::policy::TraceEvent::detail`] and skip disk mutation.

use crate::errors::ForthicError;
use crate::literals::ForthicValue;
use crate::module::{InterpreterContext, Module, Word};
use crate::policy::{
    Capability, CapabilitySet, LiftingMeta, StackEffect, StackType, WordProperties,
};
use crate::verify::path_matches_prefix;
use crate::word_options::WordOptions;
use chrono::{DateTime, SecondsFormat, Utc};
use indexmap::IndexMap;
use regex::Regex;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const HERO_FLOW_PATTERN: &str = r#"# requires: git, github, fs, llm
14 DAYS AGO git.LOG                                    .commits STORE
"forthic/forthic-rs" "open" github.ISSUES              .issues  STORE
.commits LOAD .issues LOAD  .label JOIN-BY             .joined  STORE
.joined LOAD "Draft release notes & highlight open risks" llm.ASK  "reports/release-brief.md" fs.WRITE"#;

/// Configuration for the immutable `fs` host capability module.
#[derive(Debug, Clone)]
pub struct FsHostConfig {
    /// Base directory for resolving relative paths (e.g. `.` or a workspace dir).
    pub root: PathBuf,
    /// Declared & runtime-enforced read allowlist paths.
    pub read_paths: Vec<PathBuf>,
    /// Declared & runtime-enforced write allowlist paths.
    pub write_paths: Vec<PathBuf>,
    /// Declared & runtime-enforced delete allowlist paths (default empty — never implied by `write_paths`).
    pub delete_paths: Vec<PathBuf>,
}

impl FsHostConfig {
    /// Create a default config scoped to `root` for reads, `root/reports` for writes,
    /// and empty `delete_paths` (deletion is denied by default).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let default_write = if root == Path::new(".") {
            PathBuf::from("reports/")
        } else {
            root.join("reports")
        };
        Self {
            read_paths: vec![root.clone()],
            write_paths: vec![default_write],
            delete_paths: Vec::new(),
            root,
        }
    }

    pub fn with_read_paths<I, P>(mut self, paths: I) -> Self
    where
        I: IntoIterator<Item = P>,
        P: Into<PathBuf>,
    {
        self.read_paths = paths.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_write_paths<I, P>(mut self, paths: I) -> Self
    where
        I: IntoIterator<Item = P>,
        P: Into<PathBuf>,
    {
        self.write_paths = paths.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_delete_paths<I, P>(mut self, paths: I) -> Self
    where
        I: IntoIterator<Item = P>,
        P: Into<PathBuf>,
    {
        self.delete_paths = paths.into_iter().map(Into::into).collect();
        self
    }

    /// Resolve a user-supplied path against `self.root` (unless already absolute or `~`-prefixed).
    fn resolve(&self, raw: &str) -> PathBuf {
        let p = Path::new(raw);
        if p.is_absolute() || raw.starts_with('~') || self.root == Path::new(".") {
            p.to_path_buf()
        } else if raw == "." || raw.is_empty() {
            self.root.clone()
        } else {
            self.root.join(p)
        }
    }

    fn read_capabilities(&self) -> CapabilitySet {
        if self.read_paths.is_empty() {
            CapabilitySet::singleton(Capability::FsRead(self.root.clone()))
        } else {
            self.read_paths
                .iter()
                .cloned()
                .map(Capability::FsRead)
                .collect()
        }
    }

    fn write_capabilities(&self) -> CapabilitySet {
        if self.write_paths.is_empty() {
            let fallback = if self.root == Path::new(".") {
                PathBuf::from("reports/")
            } else {
                self.root.join("reports")
            };
            CapabilitySet::singleton(Capability::FsWrite(fallback))
        } else {
            self.write_paths
                .iter()
                .cloned()
                .map(Capability::FsWrite)
                .collect()
        }
    }

    fn delete_capabilities(&self) -> CapabilitySet {
        if self.delete_paths.is_empty() {
            // Always declare an FsDelete capability so `verify()` blocks `fs.RM`
            // pre-flight whenever `fs_delete` is not explicitly granted in policy.toml.
            CapabilitySet::singleton(Capability::FsDelete(self.root.clone()))
        } else {
            self.delete_paths
                .iter()
                .cloned()
                .map(Capability::FsDelete)
                .collect()
        }
    }

    fn is_canonical_allowed(canonical_target: &Path, allowlist: &[PathBuf]) -> bool {
        allowlist.iter().any(|allow| {
            if allow == Path::new("*") {
                return true;
            }
            let canonical_allow = canonicalize_for_check(allow);
            path_matches_prefix(canonical_target, &canonical_allow)
        })
    }

    fn is_read_path_allowed(&self, path: &Path) -> bool {
        let canonical = canonicalize_for_check(path);
        Self::is_canonical_allowed(&canonical, &self.read_paths)
    }

    fn check_read_allowed(&self, word: &str, raw: &str) -> Result<PathBuf, ForthicError> {
        let resolved = self.resolve(raw);
        let canonical = canonicalize_for_check(&resolved);
        if !Self::is_canonical_allowed(&canonical, &self.read_paths) {
            return Err(ForthicError::PolicyDenied {
                forthic: String::new(),
                word: word.to_string(),
                reason: format!(
                    "Path '{}' (resolved to '{}') is outside the configured fs read allowlist",
                    resolved.display(),
                    canonical.display()
                ),
                location: None,
                cause: None,
            });
        }
        Ok(canonical)
    }

    fn check_write_allowed(&self, word: &str, raw: &str) -> Result<PathBuf, ForthicError> {
        let resolved = self.resolve(raw);
        let canonical = canonicalize_for_check(&resolved);
        if !Self::is_canonical_allowed(&canonical, &self.write_paths) {
            return Err(ForthicError::PolicyDenied {
                forthic: String::new(),
                word: word.to_string(),
                reason: format!(
                    "Path '{}' (resolved to '{}') is outside the configured fs write allowlist",
                    resolved.display(),
                    canonical.display()
                ),
                location: None,
                cause: None,
            });
        }
        Ok(canonical)
    }

    fn check_delete_allowed(&self, raw: &str) -> Result<PathBuf, ForthicError> {
        let resolved = self.resolve(raw);
        let canonical = canonicalize_for_check(&resolved);
        if !Self::is_canonical_allowed(&canonical, &self.delete_paths) {
            return Err(ForthicError::PolicyDenied {
                forthic: String::new(),
                word: "fs.RM".to_string(),
                reason: format!(
                    "Path '{}' (resolved to '{}') is outside the configured fs_delete allowlist (fs_write never grants deletion)",
                    resolved.display(),
                    canonical.display()
                ),
                location: None,
                cause: None,
            });
        }
        Ok(canonical)
    }
}

/// Canonicalize `path` for allowlist prefix checking:
/// - If `path` exists, returns `fs::canonicalize(path)`.
/// - If `path` is a dangling symlink, resolves its target via `fs::read_link`
///   and canonicalizes that target's nearest existing ancestor.
/// - For new paths (e.g. `fs.WRITE` creating a new file or subdir), canonicalizes
///   the nearest existing ancestor and cleanly joins the remaining normalized suffix.
fn canonicalize_for_check(path: &Path) -> PathBuf {
    canonicalize_for_check_inner(path, 0)
}

fn canonicalize_for_check_inner(path: &Path, depth: u8) -> PathBuf {
    use std::path::Component;

    if path == Path::new("*") || depth > 16 {
        return path.to_path_buf();
    }
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    // Handle dangling symlinks whose final component is a symlink to a non-existent target.
    if let Ok(link_target) = fs::read_link(path) {
        let joined = if link_target.is_absolute() {
            link_target
        } else {
            let parent = match path.parent() {
                Some(p) if !p.as_os_str().is_empty() => p,
                _ => Path::new("."),
            };
            parent.join(link_target)
        };
        return canonicalize_for_check_inner(&joined, depth + 1);
    }

    // Walk up ancestors until we find one that exists and can be canonicalized.
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path;
    loop {
        let probe = if cur.as_os_str().is_empty() {
            Path::new(".")
        } else {
            cur
        };
        if let Ok(mut base) = fs::canonicalize(probe) {
            for part in suffix.into_iter().rev() {
                let p = Path::new(&part);
                for comp in p.components() {
                    match comp {
                        Component::CurDir => {}
                        Component::ParentDir => {
                            base.pop();
                        }
                        Component::Normal(s) => base.push(s),
                        Component::RootDir | Component::Prefix(_) => {}
                    }
                }
            }
            return base;
        }
        match (cur.file_name(), cur.parent()) {
            (Some(name), Some(parent)) => {
                suffix.push(name.to_os_string());
                cur = parent;
            }
            _ => {
                // Fall back to lexical normalization against CWD if relative.
                let mut base = if path.is_relative() {
                    std::env::current_dir().unwrap_or_default()
                } else {
                    PathBuf::new()
                };
                for comp in path.components() {
                    match comp {
                        Component::CurDir => {}
                        Component::ParentDir => {
                            base.pop();
                        }
                        Component::Normal(s) => base.push(s),
                        Component::RootDir => base.push(std::path::MAIN_SEPARATOR_STR),
                        Component::Prefix(pre) => base.push(pre.as_os_str()),
                    }
                }
                return base;
            }
        }
    }
}

/// Construct the immutable `fs` host module (6 orthogonal words + `fs.RECENT` + compat `fs.LIST`).
pub fn fs_module(config: FsHostConfig) -> Module {
    let cfg = Arc::new(config);
    let mut module = Module::new("fs".to_string());
    module.add_exportable_word(Arc::new(FsLsWord {
        config: Arc::clone(&cfg),
    }));
    module.add_exportable_word(Arc::new(FsRecentWord {
        config: Arc::clone(&cfg),
    }));
    module.add_exportable_word(Arc::new(FsReadWord {
        config: Arc::clone(&cfg),
    }));
    module.add_exportable_word(Arc::new(FsGrepWord {
        config: Arc::clone(&cfg),
    }));
    module.add_exportable_word(Arc::new(FsWriteWord {
        config: Arc::clone(&cfg),
    }));
    module.add_exportable_word(Arc::new(FsPatchWord {
        config: Arc::clone(&cfg),
    }));
    module.add_exportable_word(Arc::new(FsRmWord {
        config: Arc::clone(&cfg),
    }));
    module.add_exportable_word(Arc::new(FsListWord { config: cfg }));
    module
}

// ========================================
// Helpers: WordOptions, Glob, Listing
// ========================================

fn pop_optional_options(ctx: &mut dyn InterpreterContext) -> WordOptions {
    if matches!(ctx.stack_peek(), Some(ForthicValue::WordOptions(_))) {
        if let Ok(ForthicValue::WordOptions(opts)) = ctx.stack_pop() {
            return opts;
        }
    }
    WordOptions::new()
}

fn opt_string(opts: &WordOptions, key: &str) -> Option<String> {
    match opts.get(key) {
        Some(ForthicValue::String(s)) | Some(ForthicValue::DotSymbol(s)) => Some(s.clone()),
        _ => None,
    }
}

/// Simple wildcard matcher supporting `*` (0+ chars) and `?` (single char).
fn glob_matches(pattern: &str, text: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let mut dp = vec![vec![false; t.len() + 1]; p.len() + 1];
    dp[0][0] = true;
    for i in 1..=p.len() {
        if p[i - 1] == '*' {
            dp[i][0] = dp[i - 1][0];
        }
    }
    for i in 1..=p.len() {
        for j in 1..=t.len() {
            if p[i - 1] == '*' {
                dp[i][j] = dp[i - 1][j] || dp[i][j - 1];
            } else if p[i - 1] == '?' || p[i - 1] == t[j - 1] {
                dp[i][j] = dp[i - 1][j - 1];
            }
        }
    }
    dp[p.len()][t.len()]
}

#[derive(Debug, Clone)]
struct LsEntry {
    name: String,
    path: String,
    size: i64,
    mtime: String,
    is_dir: bool,
}

impl LsEntry {
    fn to_forthic_value(&self) -> ForthicValue {
        let mut rec = IndexMap::new();
        rec.insert("name".to_string(), ForthicValue::String(self.name.clone()));
        rec.insert("path".to_string(), ForthicValue::String(self.path.clone()));
        rec.insert("size".to_string(), ForthicValue::Int(self.size));
        rec.insert(
            "mtime".to_string(),
            ForthicValue::String(self.mtime.clone()),
        );
        rec.insert("is_dir".to_string(), ForthicValue::Bool(self.is_dir));
        ForthicValue::Record(rec)
    }
}

struct LsParams {
    dir: String,
    glob: String,
    recursive: bool,
    by: String,
    desc: bool,
    limit: Option<usize>,
    files_only: bool,
}

fn collect_ls_entries(
    config: &FsHostConfig,
    canonical_root: &Path,
    dir: &Path,
    glob: &str,
    recursive: bool,
    files_only: bool,
    out: &mut Vec<LsEntry>,
) -> Result<(), ForthicError> {
    let entries = fs::read_dir(dir).map_err(|e| ForthicError::InvalidOperation {
        forthic: String::new(),
        message: format!("fs.LS failed reading '{}': {e}", dir.display()),
        location: None,
        cause: None,
    })?;

    for entry_res in entries {
        let entry = entry_res.map_err(|e| ForthicError::InvalidOperation {
            forthic: String::new(),
            message: format!("fs.LS failed reading entry in '{}': {e}", dir.display()),
            location: None,
            cause: None,
        })?;
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if recursive && name == ".git" {
            continue;
        }
        let sym_meta = match fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let meta = if sym_meta.file_type().is_symlink() {
            // Skip any symlink whose canonical target escapes the allowlisted read roots.
            if !config.is_read_path_allowed(&p) {
                continue;
            }
            match fs::metadata(&p) {
                Ok(m) => m,
                Err(_) => continue,
            }
        } else {
            sym_meta
        };
        let is_dir = meta.is_dir();
        let rel_path = p
            .strip_prefix(canonical_root)
            .or_else(|_| p.strip_prefix(&config.root))
            .unwrap_or(&p)
            .to_string_lossy()
            .into_owned();

        let matched = if glob.contains('/') {
            glob_matches(glob, &rel_path)
        } else {
            glob_matches(glob, &name)
        };

        if matched && (!files_only || !is_dir) {
            let mtime = meta
                .modified()
                .ok()
                .map(|st| DateTime::<Utc>::from(st).to_rfc3339_opts(SecondsFormat::Secs, true))
                .unwrap_or_default();
            out.push(LsEntry {
                name,
                path: rel_path,
                size: meta.len() as i64,
                mtime,
                is_dir,
            });
        }

        if recursive && is_dir {
            let _ =
                collect_ls_entries(config, canonical_root, &p, glob, recursive, files_only, out);
        }
    }
    Ok(())
}

fn execute_ls(
    config: &FsHostConfig,
    word_name: &str,
    params: LsParams,
    ctx: &mut dyn InterpreterContext,
) -> Result<(), ForthicError> {
    let resolved = config.check_read_allowed(word_name, &params.dir)?;
    let canonical_root = canonicalize_for_check(&config.root);
    let mut entries = Vec::new();
    collect_ls_entries(
        config,
        &canonical_root,
        &resolved,
        &params.glob,
        params.recursive,
        params.files_only,
        &mut entries,
    )?;

    entries.sort_by(|a, b| {
        let ord = match params.by.as_str() {
            "path" => a.path.cmp(&b.path),
            "size" => a.size.cmp(&b.size).then_with(|| a.path.cmp(&b.path)),
            "mtime" => a.mtime.cmp(&b.mtime).then_with(|| a.path.cmp(&b.path)),
            _ => a.name.cmp(&b.name).then_with(|| a.path.cmp(&b.path)),
        };
        if params.desc {
            ord.reverse()
        } else {
            ord
        }
    });

    if let Some(lim) = params.limit {
        entries.truncate(lim);
    }

    ctx.record_trace_detail(format!(
        "listed {} entry/entries in {} (glob={}, by={}, desc={})",
        entries.len(),
        resolved.display(),
        params.glob,
        params.by,
        params.desc
    ));
    ctx.stack_push(ForthicValue::Array(
        entries.iter().map(LsEntry::to_forthic_value).collect(),
    ));
    Ok(())
}

// ========================================
// 1. `fs.LS` & Prelude `fs.RECENT`
// ========================================

struct FsLsWord {
    config: Arc<FsHostConfig>,
}

impl Word for FsLsWord {
    fn name(&self) -> &str {
        "LS"
    }

    fn signature(&self) -> StackEffect {
        StackEffect::new(vec![], vec![StackType::List])
    }

    fn capabilities(&self) -> CapabilitySet {
        self.config.read_capabilities()
    }

    fn properties(&self) -> WordProperties {
        WordProperties::impure().with_idempotent(true)
    }

    fn lifting(&self) -> LiftingMeta {
        LiftingMeta::new(
            "List directory entries as { .name, .path, .size, .mtime, .is_dir } records (zero-arg default .dir \".\"). Options: { .dir \".\" .glob \"*\" .recursive FALSE .by .name|.size|.mtime|.path .desc FALSE .limit NULL .files_only FALSE } ~>",
        )
        .with_examples([
            "fs.LS",
            "{ .dir \"src\" .glob \"*.rs\" .recursive TRUE .files_only TRUE } ~> fs.LS",
        ])
        .with_flow_pattern(HERO_FLOW_PATTERN)
    }

    fn execute(&self, ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let opts = pop_optional_options(ctx);
        let limit = opts
            .get_int("limit")
            .and_then(|n| if n >= 0 { Some(n as usize) } else { None });
        let params = LsParams {
            dir: opt_string(&opts, "dir").unwrap_or_else(|| ".".to_string()),
            glob: opt_string(&opts, "glob").unwrap_or_else(|| "*".to_string()),
            recursive: opts.get_bool("recursive").unwrap_or(false),
            by: opt_string(&opts, "by").unwrap_or_else(|| "name".to_string()),
            desc: opts.get_bool("desc").unwrap_or(false),
            limit,
            files_only: opts.get_bool("files_only").unwrap_or(false),
        };
        execute_ls(&self.config, "fs.LS", params, ctx)
    }
}

struct FsRecentWord {
    config: Arc<FsHostConfig>,
}

impl Word for FsRecentWord {
    fn name(&self) -> &str {
        "RECENT"
    }

    fn signature(&self) -> StackEffect {
        StackEffect::new(vec![], vec![StackType::List])
    }

    fn capabilities(&self) -> CapabilitySet {
        self.config.read_capabilities()
    }

    fn properties(&self) -> WordProperties {
        WordProperties::impure().with_idempotent(true)
    }

    fn lifting(&self) -> LiftingMeta {
        LiftingMeta::new(
            "List most recently modified files as { .name, .path, .size, .mtime, .is_dir } (defaults: .dir \".\", .limit 10, .files_only TRUE, .glob \"*\", sorted by .mtime desc). Options: { .dir \"drafts\" .limit 5 .glob \"*.pdf\" .recursive FALSE } ~>",
        )
        .with_examples([
            "fs.RECENT",
            "{ .dir \"drafts\" .limit 5 .glob \"*.pdf\" } ~> fs.RECENT",
        ])
        .with_flow_pattern(HERO_FLOW_PATTERN)
    }

    fn execute(&self, ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let opts = pop_optional_options(ctx);
        let limit = match opts.get("limit") {
            Some(ForthicValue::Null) => None,
            Some(ForthicValue::Int(n)) if *n >= 0 => Some(*n as usize),
            _ => Some(10),
        };
        let params = LsParams {
            dir: opt_string(&opts, "dir").unwrap_or_else(|| ".".to_string()),
            glob: opt_string(&opts, "glob").unwrap_or_else(|| "*".to_string()),
            recursive: opts.get_bool("recursive").unwrap_or(false),
            by: opt_string(&opts, "by").unwrap_or_else(|| "mtime".to_string()),
            desc: opts.get_bool("desc").unwrap_or(true),
            limit,
            files_only: opts.get_bool("files_only").unwrap_or(true),
        };
        execute_ls(&self.config, "fs.RECENT", params, ctx)
    }
}

// ========================================
// 2. `fs.READ`
// ========================================

struct FsReadWord {
    config: Arc<FsHostConfig>,
}

impl Word for FsReadWord {
    fn name(&self) -> &str {
        "READ"
    }

    fn signature(&self) -> StackEffect {
        StackEffect::new(vec![StackType::Str], vec![StackType::Str])
    }

    fn capabilities(&self) -> CapabilitySet {
        self.config.read_capabilities()
    }

    fn properties(&self) -> WordProperties {
        WordProperties::impure().with_idempotent(true)
    }

    fn lifting(&self) -> LiftingMeta {
        LiftingMeta::new(
            "Read UTF-8 text of an allowlisted file (`path fs.READ`). Options: { .lines [start end] } ~> for 1-indexed inclusive line slice",
        )
        .with_examples([
            "\"README.md\" fs.READ",
            "\"README.md\" { .lines [1 20] } ~> fs.READ",
        ])
        .with_flow_pattern(HERO_FLOW_PATTERN)
    }

    fn execute(&self, ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let opts = pop_optional_options(ctx);
        let path_val = ctx.stack_pop()?;
        let path_str = path_val
            .as_string()
            .ok_or_else(|| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: "fs.READ expects a file path string on the stack".to_string(),
                location: None,
                cause: None,
            })?;

        let resolved = self.config.check_read_allowed("fs.READ", path_str)?;
        let content =
            fs::read_to_string(&resolved).map_err(|e| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!("fs.READ failed for '{}': {e}", resolved.display()),
                location: None,
                cause: None,
            })?;

        let result = if let Some(lines_val) = opts.get("lines") {
            let range = match lines_val {
                ForthicValue::Array(arr) => arr,
                _ => {
                    return Err(ForthicError::InvalidOperation {
                        forthic: String::new(),
                        message: "fs.READ `.lines` option expects a 2-element array [start end] (1-indexed inclusive)".to_string(),
                        location: None,
                        cause: None,
                    });
                }
            };
            if range.len() != 2 {
                return Err(ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: "fs.READ `.lines` option expects exactly 2 integers [start end] (1-indexed inclusive)".to_string(),
                    location: None,
                    cause: None,
                });
            }
            let start = range[0]
                .as_int()
                .ok_or_else(|| ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: "fs.READ `.lines` start must be an integer >= 1".to_string(),
                    location: None,
                    cause: None,
                })?;
            let end = range[1]
                .as_int()
                .ok_or_else(|| ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: "fs.READ `.lines` end must be an integer >= 1".to_string(),
                    location: None,
                    cause: None,
                })?;
            if start < 1 || end < 1 {
                return Err(ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: "fs.READ `.lines` indices are 1-indexed and must be >= 1".to_string(),
                    location: None,
                    cause: None,
                });
            }
            let all_lines: Vec<&str> = content.lines().collect();
            let s_idx = (start as usize).saturating_sub(1);
            let e_idx = (end as usize).min(all_lines.len());
            if s_idx >= all_lines.len() || s_idx >= e_idx {
                String::new()
            } else {
                all_lines[s_idx..e_idx].join("\n")
            }
        } else {
            content
        };

        ctx.record_trace_detail(format!(
            "read {} ({} bytes)",
            resolved.display(),
            result.len()
        ));
        ctx.stack_push(ForthicValue::String(result));
        Ok(())
    }
}

// ========================================
// 3. `fs.GREP`
// ========================================

struct FsGrepWord {
    config: Arc<FsHostConfig>,
}

impl Word for FsGrepWord {
    fn name(&self) -> &str {
        "GREP"
    }

    fn signature(&self) -> StackEffect {
        StackEffect::new(vec![StackType::Str], vec![StackType::List])
    }

    fn capabilities(&self) -> CapabilitySet {
        self.config.read_capabilities()
    }

    fn properties(&self) -> WordProperties {
        WordProperties::impure().with_idempotent(true)
    }

    fn lifting(&self) -> LiftingMeta {
        LiftingMeta::new(
            "Search text files under an allowlisted directory returning { .path, .line, .text } records (skips binary files and .git/). Options: { .dir \".\" .glob \"*\" .regex TRUE .limit 50 } ~>",
        )
        .with_examples([
            "\"TODO\" fs.GREP",
            "\"fn main\" { .dir \"src\" .glob \"*.rs\" .regex FALSE .limit 20 } ~> fs.GREP",
        ])
        .with_flow_pattern(HERO_FLOW_PATTERN)
    }

    fn execute(&self, ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let opts = pop_optional_options(ctx);
        let pat_val = ctx.stack_pop()?;
        let pattern = pat_val
            .as_string()
            .ok_or_else(|| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: "fs.GREP expects a pattern string on the stack".to_string(),
                location: None,
                cause: None,
            })?;

        let dir = opt_string(&opts, "dir").unwrap_or_else(|| ".".to_string());
        let glob = opt_string(&opts, "glob").unwrap_or_else(|| "*".to_string());
        let use_regex = opts.get_bool("regex").unwrap_or(true);
        let limit = opts
            .get_int("limit")
            .and_then(|n| if n >= 0 { Some(n as usize) } else { None })
            .unwrap_or(50);

        let compiled_re = if use_regex {
            Some(
                Regex::new(pattern).map_err(|e| ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: format!("fs.GREP invalid regex '{pattern}': {e}"),
                    location: None,
                    cause: None,
                })?,
            )
        } else {
            None
        };

        let resolved = self.config.check_read_allowed("fs.GREP", &dir)?;
        let canonical_root = canonicalize_for_check(&self.config.root);
        let mut files = Vec::new();
        collect_ls_entries(
            &self.config,
            &canonical_root,
            &resolved,
            &glob,
            true,
            true,
            &mut files,
        )?;
        files.sort_by(|a, b| a.path.cmp(&b.path));

        let mut matches: Vec<ForthicValue> = Vec::new();
        'outer: for file in &files {
            let full_path = self.config.resolve(&file.path);
            let Ok(bytes) = fs::read(&full_path) else {
                continue;
            };
            // Skip binary files (NUL byte) or invalid UTF-8
            if bytes.contains(&0) {
                continue;
            }
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            for (idx, line) in text.lines().enumerate() {
                let hit = match &compiled_re {
                    Some(re) => re.is_match(line),
                    None => line.contains(pattern),
                };
                if hit {
                    let mut rec = IndexMap::new();
                    rec.insert("path".to_string(), ForthicValue::String(file.path.clone()));
                    rec.insert("line".to_string(), ForthicValue::Int((idx + 1) as i64));
                    rec.insert("text".to_string(), ForthicValue::String(line.to_string()));
                    matches.push(ForthicValue::Record(rec));
                    if matches.len() >= limit {
                        break 'outer;
                    }
                }
            }
        }

        ctx.record_trace_detail(format!(
            "grep '{}' in {} -> {} match(es)",
            pattern,
            resolved.display(),
            matches.len()
        ));
        ctx.stack_push(ForthicValue::Array(matches));
        Ok(())
    }
}

// ========================================
// 4. `fs.WRITE`
// ========================================

struct FsWriteWord {
    config: Arc<FsHostConfig>,
}

impl Word for FsWriteWord {
    fn name(&self) -> &str {
        "WRITE"
    }

    fn signature(&self) -> StackEffect {
        StackEffect::new(vec![StackType::Str, StackType::Str], vec![])
    }

    fn capabilities(&self) -> CapabilitySet {
        self.config.write_capabilities()
    }

    fn properties(&self) -> WordProperties {
        WordProperties::impure()
    }

    fn lifting(&self) -> LiftingMeta {
        LiftingMeta::new(
            "Write text content to an allowlisted path (`content path fs.WRITE`, e.g. \"hello\" \"reports/out.md\" fs.WRITE; skips disk write in dry_run mode). Options: { .append TRUE } ~>",
        )
        .with_examples([
            "\"hello\" \"reports/out.md\" fs.WRITE",
            "\"\\n- entry\" \"reports/log.md\" { .append TRUE } ~> fs.WRITE",
        ])
        .with_flow_pattern(HERO_FLOW_PATTERN)
    }

    fn execute(&self, ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let opts = pop_optional_options(ctx);
        let append = opts.get_bool("append").unwrap_or(false);

        let path_val = ctx.stack_pop()?;
        let content_val = ctx.stack_pop()?;

        let path_str = path_val.as_string().ok_or_else(|| ForthicError::InvalidOperation {
            forthic: String::new(),
            message: "fs.WRITE expects `( content:str path:str -- )`; top of stack must be a path string".to_string(),
            location: None,
            cause: None,
        })?;
        let content_str = content_val.as_string().ok_or_else(|| ForthicError::InvalidOperation {
            forthic: String::new(),
            message: "fs.WRITE expects `( content:str path:str -- )`; content must be a string (use TO-STRING or TO-JSON first)".to_string(),
            location: None,
            cause: None,
        })?;

        let resolved = self.config.check_write_allowed("fs.WRITE", path_str)?;
        let dry_run = ctx.exec_context().map(|c| c.dry_run).unwrap_or(false);

        if dry_run {
            let verb = if append {
                "planned append"
            } else {
                "planned write"
            };
            ctx.record_trace_detail(format!(
                "{verb}: {} ({} bytes)",
                resolved.display(),
                content_str.len()
            ));
            return Ok(());
        }

        if let Some(parent) = resolved.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: format!(
                        "fs.WRITE failed creating parent directory '{}': {e}",
                        parent.display()
                    ),
                    location: None,
                    cause: None,
                })?;
            }
        }

        if append {
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&resolved)
                .map_err(|e| ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: format!(
                        "fs.WRITE append open failed for '{}': {e}",
                        resolved.display()
                    ),
                    location: None,
                    cause: None,
                })?;
            file.write_all(content_str.as_bytes())
                .map_err(|e| ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: format!("fs.WRITE append failed for '{}': {e}", resolved.display()),
                    location: None,
                    cause: None,
                })?;
            ctx.record_trace_detail(format!(
                "appended: {} ({} bytes)",
                resolved.display(),
                content_str.len()
            ));
        } else {
            fs::write(&resolved, content_str).map_err(|e| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!("fs.WRITE failed for '{}': {e}", resolved.display()),
                location: None,
                cause: None,
            })?;
            ctx.record_trace_detail(format!(
                "wrote: {} ({} bytes)",
                resolved.display(),
                content_str.len()
            ));
        }
        Ok(())
    }
}

// ========================================
// 5. `fs.PATCH`
// ========================================

struct FsPatchWord {
    config: Arc<FsHostConfig>,
}

impl Word for FsPatchWord {
    fn name(&self) -> &str {
        "PATCH"
    }

    fn signature(&self) -> StackEffect {
        StackEffect::new(vec![StackType::Str, StackType::Str, StackType::Str], vec![])
    }

    fn capabilities(&self) -> CapabilitySet {
        self.config
            .read_capabilities()
            .union(&self.config.write_capabilities())
    }

    fn properties(&self) -> WordProperties {
        WordProperties::impure()
    }

    fn lifting(&self) -> LiftingMeta {
        LiftingMeta::new(
            "Exact single-match search-and-replace inside an allowlisted file (`old new path fs.PATCH`); fails loudly if `old` is missing or matches more than once (dry-run safe)",
        )
        .with_examples([
            "\"v0.1\" \"v1.0\" \"reports/release.md\" fs.PATCH",
        ])
        .with_flow_pattern(HERO_FLOW_PATTERN)
    }

    fn execute(&self, ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let path_val = ctx.stack_pop()?;
        let new_val = ctx.stack_pop()?;
        let old_val = ctx.stack_pop()?;

        let path_str = path_val
            .as_string()
            .ok_or_else(|| ForthicError::InvalidOperation {
                forthic: String::new(),
                message:
                    "fs.PATCH expects `( old:str new:str path:str -- )`; path must be a string"
                        .to_string(),
                location: None,
                cause: None,
            })?;
        let new_str = new_val
            .as_string()
            .ok_or_else(|| ForthicError::InvalidOperation {
                forthic: String::new(),
                message:
                    "fs.PATCH expects `( old:str new:str path:str -- )`; new text must be a string"
                        .to_string(),
                location: None,
                cause: None,
            })?;
        let old_str = old_val
            .as_string()
            .ok_or_else(|| ForthicError::InvalidOperation {
                forthic: String::new(),
                message:
                    "fs.PATCH expects `( old:str new:str path:str -- )`; old text must be a string"
                        .to_string(),
                location: None,
                cause: None,
            })?;

        if old_str.is_empty() {
            return Err(ForthicError::InvalidOperation {
                forthic: String::new(),
                message: "fs.PATCH `old` target string must not be empty".to_string(),
                location: None,
                cause: None,
            });
        }

        let resolved = self.config.check_read_allowed("fs.PATCH", path_str)?;
        self.config.check_write_allowed("fs.PATCH", path_str)?;

        let content =
            fs::read_to_string(&resolved).map_err(|e| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!("fs.PATCH failed reading '{}': {e}", resolved.display()),
                location: None,
                cause: None,
            })?;

        let count = content.matches(old_str).count();
        if count == 0 {
            return Err(ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!("fs.PATCH target not found in '{}'", resolved.display()),
                location: None,
                cause: None,
            });
        }
        if count > 1 {
            return Err(ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!(
                    "fs.PATCH target matched {count} times in '{}' (must match uniquely)",
                    resolved.display()
                ),
                location: None,
                cause: None,
            });
        }

        let dry_run = ctx.exec_context().map(|c| c.dry_run).unwrap_or(false);
        if dry_run {
            ctx.record_trace_detail(format!(
                "planned patch: {} (1 replacement, {} -> {} bytes)",
                resolved.display(),
                old_str.len(),
                new_str.len()
            ));
            return Ok(());
        }

        let updated = content.replacen(old_str, new_str, 1);
        fs::write(&resolved, updated).map_err(|e| ForthicError::InvalidOperation {
            forthic: String::new(),
            message: format!("fs.PATCH failed writing '{}': {e}", resolved.display()),
            location: None,
            cause: None,
        })?;

        ctx.record_trace_detail(format!(
            "patched: {} (1 replacement, {} -> {} bytes)",
            resolved.display(),
            old_str.len(),
            new_str.len()
        ));
        Ok(())
    }
}

// ========================================
// 6. `fs.RM` (separate `Capability::FsDelete`, `lossy: true`)
// ========================================

struct FsRmWord {
    config: Arc<FsHostConfig>,
}

impl Word for FsRmWord {
    fn name(&self) -> &str {
        "RM"
    }

    fn signature(&self) -> StackEffect {
        StackEffect::new(vec![StackType::Str], vec![])
    }

    fn capabilities(&self) -> CapabilitySet {
        self.config.delete_capabilities()
    }

    fn properties(&self) -> WordProperties {
        WordProperties::impure().with_lossy(true, Some("file/directory removed from disk"))
    }

    fn lifting(&self) -> LiftingMeta {
        LiftingMeta::new(
            "Delete a file or directory inside an explicit `fs_delete` allowlist (`path fs.RM`; never granted by `fs_write`; dry-run safe). Options: { .recursive FALSE } ~>",
        )
        .with_examples([
            "\"tmp/old.txt\" fs.RM",
            "\"tmp/cache\" { .recursive TRUE } ~> fs.RM",
        ])
        .with_flow_pattern(HERO_FLOW_PATTERN)
    }

    fn execute(&self, ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let opts = pop_optional_options(ctx);
        let recursive = opts.get_bool("recursive").unwrap_or(false);

        let path_val = ctx.stack_pop()?;
        let path_str = path_val
            .as_string()
            .ok_or_else(|| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: "fs.RM expects a path string on the stack".to_string(),
                location: None,
                cause: None,
            })?;

        let resolved = self.config.check_delete_allowed(path_str)?;
        let dry_run = ctx.exec_context().map(|c| c.dry_run).unwrap_or(false);
        if dry_run {
            ctx.record_trace_detail(format!(
                "planned remove: {} (recursive={recursive})",
                resolved.display()
            ));
            return Ok(());
        }

        let meta = fs::symlink_metadata(&resolved).map_err(|e| ForthicError::InvalidOperation {
            forthic: String::new(),
            message: format!("fs.RM failed inspecting '{}': {e}", resolved.display()),
            location: None,
            cause: None,
        })?;

        if meta.is_dir() {
            if !recursive {
                return Err(ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: format!(
                        "fs.RM refuses to remove directory '{}' without {{ .recursive TRUE }} ~>",
                        resolved.display()
                    ),
                    location: None,
                    cause: None,
                });
            }
            fs::remove_dir_all(&resolved).map_err(|e| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!(
                    "fs.RM failed removing directory '{}': {e}",
                    resolved.display()
                ),
                location: None,
                cause: None,
            })?;
        } else {
            fs::remove_file(&resolved).map_err(|e| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!("fs.RM failed removing file '{}': {e}", resolved.display()),
                location: None,
                cause: None,
            })?;
        }

        ctx.record_trace_detail(format!(
            "removed: {} (recursive={recursive})",
            resolved.display()
        ));
        Ok(())
    }
}

// ========================================
// Backward-compatible `fs.LIST`
// ========================================

struct FsListWord {
    config: Arc<FsHostConfig>,
}

impl Word for FsListWord {
    fn name(&self) -> &str {
        "LIST"
    }

    fn signature(&self) -> StackEffect {
        StackEffect::new(vec![StackType::Str], vec![StackType::List])
    }

    fn capabilities(&self) -> CapabilitySet {
        self.config.read_capabilities()
    }

    fn properties(&self) -> WordProperties {
        WordProperties::impure().with_idempotent(true)
    }

    fn lifting(&self) -> LiftingMeta {
        LiftingMeta::new(
            "List sorted file paths inside an allowlisted directory (compat; prefer fs.LS or fs.RECENT)",
        )
        .with_examples(["\"docs/\" fs.LIST"])
        .with_flow_pattern(HERO_FLOW_PATTERN)
    }

    fn execute(&self, ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let dir_val = ctx.stack_pop()?;
        let dir_str = dir_val
            .as_string()
            .ok_or_else(|| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: "fs.LIST expects a directory path string on the stack".to_string(),
                location: None,
                cause: None,
            })?;

        let resolved = self.config.check_read_allowed("fs.LIST", dir_str)?;
        let entries = fs::read_dir(&resolved).map_err(|e| ForthicError::InvalidOperation {
            forthic: String::new(),
            message: format!("fs.LIST failed for '{}': {e}", resolved.display()),
            location: None,
            cause: None,
        })?;

        let canonical_root = canonicalize_for_check(&self.config.root);
        let mut paths: Vec<String> = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!(
                    "fs.LIST failed reading entry in '{}': {e}",
                    resolved.display()
                ),
                location: None,
                cause: None,
            })?;
            let p = entry.path();
            if let Ok(sym) = fs::symlink_metadata(&p) {
                if sym.file_type().is_symlink() && !self.config.is_read_path_allowed(&p) {
                    continue;
                }
            }
            let display = p
                .strip_prefix(&canonical_root)
                .or_else(|_| p.strip_prefix(&self.config.root))
                .unwrap_or(&p)
                .to_string_lossy()
                .into_owned();
            paths.push(display);
        }
        paths.sort();

        ctx.record_trace_detail(format!(
            "listed {} entry/entries in {}",
            paths.len(),
            resolved.display()
        ));
        ctx.stack_push(ForthicValue::Array(
            paths.into_iter().map(ForthicValue::String).collect(),
        ));
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod symlink_security_tests {
    use super::*;
    use crate::Interpreter;
    use std::os::unix::fs::symlink;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn symlink_escape_blocked_across_read_write_ls_and_rm() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "forthic-fs-symlink-{}-{}",
            std::process::id(),
            nonce
        ));
        let repo = base.join("repo");
        let reports = repo.join("reports");
        let outside = base.join("outside");
        fs::create_dir_all(&reports).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let secret = outside.join("secret.txt");
        fs::write(&secret, "TOP_SECRET").unwrap();
        let benign = repo.join("ok.txt");
        fs::write(&benign, "hello").unwrap();

        // Create escaping symlinks inside the allowlisted repo & reports dirs
        let escape_read = repo.join("escape_read.txt");
        symlink(&secret, &escape_read).unwrap();

        let escape_write = reports.join("escape_write.txt");
        symlink(&secret, &escape_write).unwrap();

        let escape_dangling = reports.join("escape_new.txt");
        symlink(outside.join("brand_new.txt"), &escape_dangling).unwrap();

        let cfg = FsHostConfig::new(&repo)
            .with_read_paths([repo.clone()])
            .with_write_paths([reports.clone()])
            .with_delete_paths([reports.clone()]);

        let mut interp = Interpreter::standard("UTC");
        interp.register_host_module(fs_module(cfg), "fs").unwrap();

        // 1. fs.READ through escaping symlink must fail with PolicyDenied
        let err_read = interp
            .run("# requires: fs\n\"escape_read.txt\" fs.READ")
            .expect_err("escaping symlink read must be denied");
        assert!(
            matches!(err_read, ForthicError::PolicyDenied { .. }),
            "expected PolicyDenied on symlink read, got: {err_read:?}"
        );

        // 2. fs.WRITE through escaping symlink (existing & dangling) must fail with PolicyDenied
        let err_write = interp
            .run("# requires: fs\n\"pwn\" \"reports/escape_write.txt\" fs.WRITE")
            .expect_err("escaping symlink write must be denied");
        assert!(
            matches!(err_write, ForthicError::PolicyDenied { .. }),
            "expected PolicyDenied on symlink write, got: {err_write:?}"
        );

        let err_dangling = interp
            .run("# requires: fs\n\"pwn\" \"reports/escape_new.txt\" fs.WRITE")
            .expect_err("dangling escaping symlink write must be denied");
        assert!(
            matches!(err_dangling, ForthicError::PolicyDenied { .. }),
            "expected PolicyDenied on dangling symlink write, got: {err_dangling:?}"
        );
        assert_eq!(fs::read_to_string(&secret).unwrap(), "TOP_SECRET");
        assert!(!outside.join("brand_new.txt").exists());

        // 3. fs.RM through escaping symlink must fail with PolicyDenied
        let err_rm = interp
            .run("# requires: fs\n\"reports/escape_write.txt\" fs.RM")
            .expect_err("escaping symlink delete must be denied");
        assert!(
            matches!(err_rm, ForthicError::PolicyDenied { .. }),
            "expected PolicyDenied on symlink delete, got: {err_rm:?}"
        );
        assert!(secret.exists());

        // 4. fs.LS must skip escaping symlinks while returning benign files
        interp
            .run("# requires: fs\n{ .recursive TRUE .files_only TRUE } ~> fs.LS")
            .expect("fs.LS must succeed");
        let list = interp.stack_pop().unwrap();
        let rendered = format!("{list:?}");
        assert!(rendered.contains("ok.txt"));
        assert!(!rendered.contains("escape_read.txt"));
        assert!(!rendered.contains("escape_write.txt"));

        let _ = fs::remove_dir_all(&base);
    }
}
