//! Opt-in (default-OFF) local JSONL telemetry for `forthix` CLI and MCP surfaces.
//!
//! Telemetry is **disabled by default** and never creates files or directories
//! unless `FORTHIX_TELEMETRY=1` or `FORTHIX_TELEMETRY_LOG=<path>` is explicitly
//! set in the environment. Always called from the unconfined parent process
//! (outside the Landlocked execution thread).

use chrono::Utc;
use serde::Serialize;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

const MAX_ERROR_SUMMARY_CHARS: usize = 200;

/// Single compact JSONL telemetry record emitted per CLI/MCP invocation.
#[derive(Debug, Clone, Serialize)]
pub struct TelemetryEvent {
    pub ts: String,
    pub surface: String,
    pub action: String,
    pub repo: String,
    pub ok: bool,
    pub stage: String,
    pub error_summary: Option<String>,
    pub duration_ms: f64,
    pub sandbox: Option<String>,
    pub saved_hit: bool,
    pub loc: usize,
    pub words_used: Vec<String>,
}

impl TelemetryEvent {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        surface: impl Into<String>,
        action: impl Into<String>,
        repo: &Path,
        ok: bool,
        stage: impl Into<String>,
        error_summary: Option<&str>,
        duration_ms: f64,
        sandbox: Option<String>,
        saved_hit: bool,
        loc: usize,
        words_used: Vec<String>,
    ) -> Self {
        Self {
            ts: Utc::now().to_rfc3339(),
            surface: surface.into(),
            action: action.into(),
            repo: repo.display().to_string(),
            ok,
            stage: stage.into(),
            error_summary: error_summary.map(truncate_error_summary),
            duration_ms: (duration_ms * 100.0).round() / 100.0,
            sandbox,
            saved_hit,
            loc,
            words_used,
        }
    }
}

/// Truncate an error summary to a single safe line (no raw file contents or prompts).
pub fn truncate_error_summary(raw: &str) -> String {
    let first_line = raw.lines().next().unwrap_or("").trim();
    if first_line.chars().count() <= MAX_ERROR_SUMMARY_CHARS {
        first_line.to_string()
    } else {
        let mut s: String = first_line
            .chars()
            .take(MAX_ERROR_SUMMARY_CHARS.saturating_sub(1))
            .collect();
        s.push('…');
        s
    }
}

/// Resolve the opt-in telemetry log path from environment variables.
///
/// Returns `None` unless `FORTHIX_TELEMETRY=1` or `FORTHIX_TELEMETRY_LOG`
/// (non-empty) is set.
pub fn resolve_telemetry_path() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("FORTHIX_TELEMETRY_LOG") {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    if let Ok(flag) = std::env::var("FORTHIX_TELEMETRY") {
        if flag.trim() == "1" {
            if let Ok(home) = std::env::var("HOME") {
                return Some(
                    PathBuf::from(home)
                        .join(".local")
                        .join("state")
                        .join("forthix")
                        .join("telemetry.jsonl"),
                );
            }
        }
    }
    None
}

/// Append one compact JSONL line if opt-in telemetry is enabled.
/// Silently ignores I/O errors so telemetry can never break a workflow.
pub fn emit_if_enabled(event: &TelemetryEvent) {
    if let Some(path) = resolve_telemetry_path() {
        let _ = append_event(&path, event);
    }
}

/// Append one compact JSONL line to `path`, creating parent directories as needed.
pub fn append_event(path: &Path, event: &TelemetryEvent) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let line = serde_json::to_string(event)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")?;
    Ok(())
}

/// Count non-empty, non-comment lines of Forthic code.
pub fn count_code_loc(code: &str) -> usize {
    code.lines()
        .filter(|ln| {
            let t = ln.trim();
            !t.is_empty() && !t.starts_with('#')
        })
        .count()
}
