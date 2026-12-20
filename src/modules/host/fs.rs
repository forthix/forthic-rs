//! Path-scoped filesystem host module (`fs.LIST`, `fs.READ`, `fs.WRITE`).
//!
//! All paths are resolved relative to [`FsHostConfig::root`] and checked against
//! the configured read/write allowlists via component-normalized prefix matching.
//! In `ExecContext::dry_run` mode, `fs.WRITE` records the planned write in
//! [`crate::policy::TraceEvent::detail`] and skips disk mutation.

use crate::errors::ForthicError;
use crate::literals::ForthicValue;
use crate::module::{InterpreterContext, Module, Word};
use crate::policy::{
    Capability, CapabilitySet, LiftingMeta, StackEffect, StackType, WordProperties,
};
use crate::verify::path_matches_prefix;
use std::fs;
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
}

impl FsHostConfig {
    /// Create a default config scoped to `root` for reads and `root/reports` for writes.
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

    /// Resolve a user-supplied path against `self.root` (unless already absolute or `~`-prefixed).
    fn resolve(&self, raw: &str) -> PathBuf {
        let p = Path::new(raw);
        if p.is_absolute() || raw.starts_with('~') {
            p.to_path_buf()
        } else if self.root == Path::new(".") {
            p.to_path_buf()
        } else {
            self.root.join(p)
        }
    }

    fn check_read_allowed(&self, raw: &str) -> Result<PathBuf, ForthicError> {
        let resolved = self.resolve(raw);
        let allowed = self
            .read_paths
            .iter()
            .any(|allow| path_matches_prefix(&resolved, allow));
        if !allowed {
            return Err(ForthicError::PolicyDenied {
                forthic: String::new(),
                word: "fs.READ".to_string(),
                reason: format!(
                    "Path '{}' is outside the configured fs read allowlist",
                    resolved.display()
                ),
                location: None,
                cause: None,
            });
        }
        Ok(resolved)
    }

    fn check_write_allowed(&self, raw: &str) -> Result<PathBuf, ForthicError> {
        let resolved = self.resolve(raw);
        let allowed = self
            .write_paths
            .iter()
            .any(|allow| path_matches_prefix(&resolved, allow));
        if !allowed {
            return Err(ForthicError::PolicyDenied {
                forthic: String::new(),
                word: "fs.WRITE".to_string(),
                reason: format!(
                    "Path '{}' is outside the configured fs write allowlist",
                    resolved.display()
                ),
                location: None,
                cause: None,
            });
        }
        Ok(resolved)
    }
}

/// Construct the immutable `fs` host module (`fs.LIST`, `fs.READ`, `fs.WRITE`).
pub fn fs_module(config: FsHostConfig) -> Module {
    let cfg = Arc::new(config);
    let mut module = Module::new("fs".to_string());
    module.add_exportable_word(Arc::new(FsListWord {
        config: Arc::clone(&cfg),
    }));
    module.add_exportable_word(Arc::new(FsReadWord {
        config: Arc::clone(&cfg),
    }));
    module.add_exportable_word(Arc::new(FsWriteWord { config: cfg }));
    module
}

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
        self.config
            .read_paths
            .iter()
            .cloned()
            .map(Capability::FsRead)
            .collect()
    }

    fn properties(&self) -> WordProperties {
        WordProperties::impure().with_idempotent(true)
    }

    fn lifting(&self) -> LiftingMeta {
        LiftingMeta::new("List sorted file paths inside an allowlisted directory")
            .with_examples([
                "\"docs/\" fs.LIST",
                "\"issues/\" fs.LIST ( fs.READ ) MAP",
            ])
            .with_flow_pattern(HERO_FLOW_PATTERN)
    }

    fn execute(&self, ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let dir_val = ctx.stack_pop()?;
        let dir_str = dir_val.as_string().ok_or_else(|| ForthicError::InvalidOperation {
            forthic: String::new(),
            message: "fs.LIST expects a directory path string on the stack".to_string(),
            location: None,
            cause: None,
        })?;

        let resolved = self.config.check_read_allowed(dir_str)?;
        let entries = fs::read_dir(&resolved).map_err(|e| ForthicError::InvalidOperation {
            forthic: String::new(),
            message: format!("fs.LIST failed for '{}': {e}", resolved.display()),
            location: None,
            cause: None,
        })?;

        let mut paths: Vec<String> = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!("fs.LIST failed reading entry in '{}': {e}", resolved.display()),
                location: None,
                cause: None,
            })?;
            let p = entry.path();
            let display = p
                .strip_prefix(&self.config.root)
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
        self.config
            .read_paths
            .iter()
            .cloned()
            .map(Capability::FsRead)
            .collect()
    }

    fn properties(&self) -> WordProperties {
        WordProperties::impure().with_idempotent(true)
    }

    fn lifting(&self) -> LiftingMeta {
        LiftingMeta::new("Read UTF-8 text content of an allowlisted file")
            .with_examples([
                "\"README.md\" fs.READ",
                "\"issues/\" fs.LIST ( fs.READ FROM-JSON ) MAP",
            ])
            .with_flow_pattern(HERO_FLOW_PATTERN)
    }

    fn execute(&self, ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let path_val = ctx.stack_pop()?;
        let path_str = path_val.as_string().ok_or_else(|| ForthicError::InvalidOperation {
            forthic: String::new(),
            message: "fs.READ expects a file path string on the stack".to_string(),
            location: None,
            cause: None,
        })?;

        let resolved = self.config.check_read_allowed(path_str)?;
        let content = fs::read_to_string(&resolved).map_err(|e| ForthicError::InvalidOperation {
            forthic: String::new(),
            message: format!("fs.READ failed for '{}': {e}", resolved.display()),
            location: None,
            cause: None,
        })?;

        ctx.record_trace_detail(format!("read {} ({} bytes)", resolved.display(), content.len()));
        ctx.stack_push(ForthicValue::String(content));
        Ok(())
    }
}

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
        self.config
            .write_paths
            .iter()
            .cloned()
            .map(Capability::FsWrite)
            .collect()
    }

    fn properties(&self) -> WordProperties {
        WordProperties::impure()
    }

    fn lifting(&self) -> LiftingMeta {
        LiftingMeta::new(
            "Write text content to an allowlisted path (`content path fs.WRITE`, e.g. \"hello\" \"reports/out.md\" fs.WRITE; skips disk write in dry_run mode)",
        )
        .with_examples([
            "\"hello\" \"reports/out.md\" fs.WRITE",
            ".summary LOAD \"reports/briefing.md\" fs.WRITE",
        ])
        .with_flow_pattern(HERO_FLOW_PATTERN)
    }

    fn execute(&self, ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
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

        let resolved = self.config.check_write_allowed(path_str)?;
        let dry_run = ctx.exec_context().map(|c| c.dry_run).unwrap_or(false);

        if dry_run {
            ctx.record_trace_detail(format!(
                "planned write: {} ({} bytes)",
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
        Ok(())
    }
}
