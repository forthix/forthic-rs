//! Read-only Git host module (`git.LOG`).
//!
//! Runs `git -C <repo_dir> log --since=<date>` and returns an array of records:
//! `{ .hash, .author, .date, .subject, .label, .files }`.

use crate::errors::ForthicError;
use crate::literals::ForthicValue;
use crate::module::{InterpreterContext, Module, Word};
use crate::policy::{
    Capability, CapabilitySet, LiftingMeta, StackEffect, StackType, WordProperties,
};
use indexmap::IndexMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

const HERO_FLOW_PATTERN: &str = r#"# requires: git, github, fs, llm
14 DAYS AGO git.LOG                                    .commits STORE
"forthic/forthic-rs" "open" github.ISSUES              .issues  STORE
.commits LOAD .issues LOAD  .label JOIN-BY             .joined  STORE
.joined LOAD "Draft release notes & highlight open risks" llm.ASK  "reports/release-brief.md" fs.WRITE"#;

const COMMIT_DELIMITER: &str = "---FORTHIC-GIT-COMMIT---";

/// Prefer an absolute system `git` binary so Landlock-confined threads do not
/// hit `EACCES` searching user `$PATH` directories (and to avoid `$PATH` hijacking).
fn resolve_git_binary() -> &'static str {
    for candidate in ["/usr/bin/git", "/bin/git", "/usr/local/bin/git"] {
        if std::path::Path::new(candidate).exists() {
            return candidate;
        }
    }
    "git"
}

/// Configuration for the immutable `git` host capability module.
#[derive(Debug, Clone)]
pub struct GitHostConfig {
    /// Repository directory passed to `git -C <repo_dir>`.
    pub repo_dir: PathBuf,
}

impl GitHostConfig {
    pub fn new(repo_dir: impl Into<PathBuf>) -> Self {
        Self {
            repo_dir: repo_dir.into(),
        }
    }
}

/// Construct the immutable `git` host module (`git.LOG`).
pub fn git_module(config: GitHostConfig) -> Module {
    let mut module = Module::new("git".to_string());
    module.add_exportable_word(Arc::new(GitLogWord {
        config: Arc::new(config),
    }));
    module
}

struct GitLogWord {
    config: Arc<GitHostConfig>,
}

impl Word for GitLogWord {
    fn name(&self) -> &str {
        "LOG"
    }

    fn signature(&self) -> StackEffect {
        StackEffect::new(vec![StackType::Any], vec![StackType::List])
    }

    fn capabilities(&self) -> CapabilitySet {
        [
            Capability::FsRead(self.config.repo_dir.clone()),
            Capability::ProcessExec("git".to_string()),
        ]
        .into_iter()
        .collect()
    }

    fn properties(&self) -> WordProperties {
        WordProperties::impure().with_idempotent(true)
    }

    fn lifting(&self) -> LiftingMeta {
        LiftingMeta::new(
            "Read git commits since a DateTime, Date, or ISO date string into { .hash, .author, .date, .subject, .label, .files } records",
        )
        .with_examples([
            "14 DAYS AGO git.LOG",
            "\"2026-12-01\" git.LOG .label GROUP-BY",
        ])
        .with_flow_pattern(HERO_FLOW_PATTERN)
    }

    fn execute(&self, ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let since_val = ctx.stack_pop()?;
        let since_str = match since_val {
            ForthicValue::DateTime(dt) => dt.to_rfc3339(),
            ForthicValue::Date(d) => d.format("%Y-%m-%d").to_string(),
            ForthicValue::String(s) => s,
            other => {
                return Err(ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: format!(
                        "git.LOG expects a DateTime (e.g. `14 DAYS AGO`), Date, or ISO date string; got {:?}",
                        other
                    ),
                    location: None,
                    cause: None,
                });
            }
        };

        let format_arg = format!("--format={COMMIT_DELIMITER}%n%H%n%an%n%aI%n%s");
        let output = Command::new(resolve_git_binary())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .arg("-C")
            .arg(&self.config.repo_dir)
            .arg("log")
            .arg(format!("--since={since_str}"))
            .arg("--name-only")
            .arg(&format_arg)
            .output()
            .map_err(|e| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!(
                    "git.LOG failed spawning git in '{}': {e}",
                    self.config.repo_dir.display()
                ),
                location: None,
                cause: None,
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!(
                    "git.LOG failed in '{}': {}",
                    self.config.repo_dir.display(),
                    stderr.trim()
                ),
                location: None,
                cause: None,
            });
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let commits = parse_git_log_output(&stdout);

        ctx.record_trace_detail(format!(
            "git log --since={since_str} ({} commit(s))",
            commits.len()
        ));
        ctx.stack_push(ForthicValue::Array(commits));
        Ok(())
    }
}

fn parse_git_log_output(stdout: &str) -> Vec<ForthicValue> {
    let mut commits = Vec::new();

    for chunk in stdout.split(COMMIT_DELIMITER) {
        let trimmed = chunk.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut lines = trimmed.lines();
        let hash = match lines.next() {
            Some(h) if !h.trim().is_empty() => h.trim().to_string(),
            _ => continue,
        };
        let author = lines.next().unwrap_or("").trim().to_string();
        let date = lines.next().unwrap_or("").trim().to_string();
        let subject = lines.next().unwrap_or("").trim().to_string();
        let files: Vec<String> = lines
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(ToString::to_string)
            .collect();

        let label = derive_commit_label(&subject, &files);

        let mut rec = IndexMap::new();
        rec.insert("hash".to_string(), ForthicValue::String(hash));
        rec.insert("author".to_string(), ForthicValue::String(author));
        rec.insert("date".to_string(), ForthicValue::String(date));
        rec.insert("subject".to_string(), ForthicValue::String(subject));
        rec.insert("label".to_string(), ForthicValue::String(label));
        rec.insert(
            "files".to_string(),
            ForthicValue::Array(files.into_iter().map(ForthicValue::String).collect()),
        );
        commits.push(ForthicValue::Record(rec));
    }

    commits
}

/// Derive a lowercase component/topic `.label` from a commit subject or files
/// so commits join cleanly with GitHub issue labels via `JOIN-BY`.
///
/// Precedence:
/// 1. Conventional commit scope: `feat(verify): ...` → `"verify"`
/// 2. Conventional commit type: `fix: ...` → `"fix"`
/// 3. First path segment of first changed file: `docs/UNLOCKS.md` → `"docs"`
/// 4. Fallback: `"general"`
fn derive_commit_label(subject: &str, files: &[String]) -> String {
    if let Some((prefix, _rest)) = subject.split_once(':') {
        let prefix = prefix.trim().trim_end_matches('!');
        if let (Some(open), Some(close)) = (prefix.find('('), prefix.rfind(')')) {
            if close > open + 1 {
                let scope = prefix[open + 1..close].trim();
                if !scope.is_empty() {
                    return scope.to_ascii_lowercase();
                }
            }
        }
        if !prefix.is_empty()
            && prefix
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return prefix.to_ascii_lowercase();
        }
    }

    if let Some(first_file) = files.first() {
        if let Some(seg) = first_file.split('/').next() {
            if !seg.is_empty() {
                return seg.to_ascii_lowercase();
            }
        }
    }

    "general".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_derive_commit_label() {
        assert_eq!(
            derive_commit_label("feat(verify): add static checker", &[]),
            "verify"
        );
        assert_eq!(
            derive_commit_label("fix(auth)!: tighten token check", &[]),
            "auth"
        );
        assert_eq!(derive_commit_label("docs: update readme", &[]), "docs");
        assert_eq!(
            derive_commit_label("Update release notes", &["reports/brief.md".to_string()]),
            "reports"
        );
        assert_eq!(derive_commit_label("Initial commit", &[]), "general");
    }
}
