//! GitHub Issues host module (`github.ISSUES`).
//!
//! Fetches public repository issues synchronously via
//! `GET https://api.github.com/repos/{repo}/issues?state={state}` or replays a
//! deterministic local JSON fixture (`GithubHostConfig::fixture_path` or
//! `FORTHIC_GITHUB_FIXTURE` env var) for reproducible offline benchmarks.
//!
//! Declares `Capability::Net("api.github.com")` and policy tag `"untrusted:input"`.

use crate::errors::ForthicError;
use crate::literals::ForthicValue;
use crate::module::{InterpreterContext, Module, Word};
use crate::policy::{
    Capability, CapabilitySet, LiftingMeta, StackEffect, StackType, WordProperties,
};
use indexmap::IndexMap;
use serde_json::Value as JsonValue;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

const HERO_FLOW_PATTERN: &str = r#"# requires: git, github, fs, llm
14 DAYS AGO git.LOG                                    .commits STORE
"forthic/forthic-rs" "open" github.ISSUES              .issues  STORE
.commits LOAD .issues LOAD  .label JOIN-BY             .joined  STORE
.joined LOAD "Draft release notes & highlight open risks" llm.ASK  "reports/release-brief.md" fs.WRITE"#;

/// Environment variable overriding live GitHub API calls with a local JSON fixture.
pub const GITHUB_FIXTURE_ENV: &str = "FORTHIC_GITHUB_FIXTURE";

/// Configuration for the immutable `github` host capability module.
#[derive(Debug, Clone, Default)]
pub struct GithubHostConfig {
    /// Optional local JSON fixture path for deterministic offline replay.
    pub fixture_path: Option<PathBuf>,
    /// Optional GitHub API bearer token (falls back to `GITHUB_TOKEN` env var if unset).
    pub token: Option<String>,
}

impl GithubHostConfig {
    pub fn live() -> Self {
        Self::default()
    }

    pub fn from_fixture(path: impl Into<PathBuf>) -> Self {
        Self {
            fixture_path: Some(path.into()),
            token: None,
        }
    }

    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    fn effective_fixture_path(&self) -> Option<PathBuf> {
        if let Some(p) = &self.fixture_path {
            return Some(p.clone());
        }
        std::env::var(GITHUB_FIXTURE_ENV)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
    }
}

/// Construct the immutable `github` host module (`github.ISSUES`).
pub fn github_module(config: GithubHostConfig) -> Module {
    let mut module = Module::new("github".to_string());
    module.add_exportable_word(Arc::new(GithubIssuesWord {
        config: Arc::new(config),
    }));
    module
}

struct GithubIssuesWord {
    config: Arc<GithubHostConfig>,
}

impl Word for GithubIssuesWord {
    fn name(&self) -> &str {
        "ISSUES"
    }

    fn signature(&self) -> StackEffect {
        StackEffect::new(vec![StackType::Str, StackType::Str], vec![StackType::List])
    }

    fn capabilities(&self) -> CapabilitySet {
        CapabilitySet::singleton(Capability::Net("api.github.com".to_string()))
    }

    fn properties(&self) -> WordProperties {
        WordProperties::impure()
            .with_idempotent(true)
            .with_tag("untrusted:input")
    }

    fn lifting(&self) -> LiftingMeta {
        LiftingMeta::new(
            "Fetch GitHub issues for a `owner/repo` and state (`open`, `closed`, `all`) as { .number, .title, .state, .author, .label, .labels, .body, .url } records (tagged untrusted:input)",
        )
        .with_examples([
            "\"forthic/forthic-rs\" \"open\" github.ISSUES",
            "\"forthic/forthic-rs\" \"open\" github.ISSUES .label GROUP-BY",
        ])
        .with_flow_pattern(HERO_FLOW_PATTERN)
    }

    fn execute(&self, ctx: &mut dyn InterpreterContext) -> Result<(), ForthicError> {
        let state_val = ctx.stack_pop()?;
        let repo_val = ctx.stack_pop()?;

        let state = state_val
            .as_string()
            .ok_or_else(|| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: "github.ISSUES expects `( repo:str state:str -- issues:list )`; state must be a string (e.g. \"open\")".to_string(),
                location: None,
                cause: None,
            })?;
        let repo = repo_val
            .as_string()
            .ok_or_else(|| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: "github.ISSUES expects `( repo:str state:str -- issues:list )`; repo must be an \"owner/name\" string".to_string(),
                location: None,
                cause: None,
            })?;
        validate_github_repo(repo)?;

        let raw_json: JsonValue = if let Some(fixture_path) = self.config.effective_fixture_path() {
            let text =
                fs::read_to_string(&fixture_path).map_err(|e| ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: format!(
                        "github.ISSUES failed reading fixture '{}': {e}",
                        fixture_path.display()
                    ),
                    location: None,
                    cause: None,
                })?;
            let parsed: JsonValue =
                serde_json::from_str(&text).map_err(|e| ForthicError::InvalidOperation {
                    forthic: String::new(),
                    message: format!(
                        "github.ISSUES invalid JSON in fixture '{}': {e}",
                        fixture_path.display()
                    ),
                    location: None,
                    cause: None,
                })?;
            ctx.record_trace_detail(format!(
                "github.ISSUES fixture replay '{}' (repo={repo}, state={state})",
                fixture_path.display()
            ));
            parsed
        } else {
            let url = format!(
                "https://api.github.com/repos/{repo}/issues?state={}",
                urlencoding::encode(state)
            );
            let mut req = ureq::get(&url)
                .set("User-Agent", "forthic-fxsh/1.0")
                .set("Accept", "application/vnd.github+json");

            let token = self
                .config
                .token
                .clone()
                .or_else(|| std::env::var("GITHUB_TOKEN").ok().filter(|s| !s.is_empty()));
            if let Some(tok) = token {
                req = req.set("Authorization", &format!("Bearer {tok}"));
            }

            let resp = req.call().map_err(|e| ForthicError::InvalidOperation {
                forthic: String::new(),
                message: format!("github.ISSUES GET {url} failed: {e}"),
                location: None,
                cause: None,
            })?;
            let parsed: JsonValue =
                resp.into_json()
                    .map_err(|e| ForthicError::InvalidOperation {
                        forthic: String::new(),
                        message: format!("github.ISSUES failed parsing JSON from {url}: {e}"),
                        location: None,
                        cause: None,
                    })?;
            ctx.record_trace_detail(format!("GET {url}"));
            parsed
        };

        let issues = normalize_github_issues(&raw_json, state)?;
        ctx.stack_push(ForthicValue::Array(issues));
        Ok(())
    }
}

fn validate_github_repo(repo: &str) -> Result<(), ForthicError> {
    let valid_segment = |seg: &str| {
        !seg.is_empty()
            && seg != "."
            && seg != ".."
            && !seg.contains("..")
            && seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    let mut parts = repo.split('/');
    let ok = match (parts.next(), parts.next(), parts.next()) {
        (Some(owner), Some(name), None) => valid_segment(owner) && valid_segment(name),
        _ => false,
    };
    if !ok {
        return Err(ForthicError::InvalidOperation {
            forthic: String::new(),
            message: format!(
                "github.ISSUES invalid repo '{repo}': expected strict 'owner/name' format ([A-Za-z0-9._-]+/[A-Za-z0-9._-]+)"
            ),
            location: None,
            cause: None,
        });
    }
    Ok(())
}

fn normalize_github_issues(
    json: &JsonValue,
    requested_state: &str,
) -> Result<Vec<ForthicValue>, ForthicError> {
    let arr = json
        .as_array()
        .ok_or_else(|| ForthicError::InvalidOperation {
            forthic: String::new(),
            message: "github.ISSUES expected a JSON array of issues".to_string(),
            location: None,
            cause: None,
        })?;

    let mut out = Vec::new();
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        // GitHub's /issues endpoint also returns PRs with a `pull_request` object; skip them.
        if obj.contains_key("pull_request") {
            continue;
        }

        let state = obj
            .get("state")
            .and_then(JsonValue::as_str)
            .unwrap_or("open");
        if requested_state != "all" && !state.eq_ignore_ascii_case(requested_state) {
            continue;
        }

        let number = obj.get("number").and_then(JsonValue::as_i64).unwrap_or(0);
        let title = obj
            .get("title")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string();
        let body = obj
            .get("body")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string();
        let author = obj
            .get("user")
            .and_then(|u| u.get("login"))
            .and_then(JsonValue::as_str)
            .or_else(|| obj.get("author").and_then(JsonValue::as_str))
            .unwrap_or("")
            .to_string();
        let url = obj
            .get("html_url")
            .or_else(|| obj.get("url"))
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string();

        let mut labels: Vec<String> = Vec::new();
        if let Some(lbl_arr) = obj.get("labels").and_then(JsonValue::as_array) {
            for lbl in lbl_arr {
                if let Some(name) = lbl.as_str() {
                    labels.push(name.to_ascii_lowercase());
                } else if let Some(name) = lbl.get("name").and_then(JsonValue::as_str) {
                    labels.push(name.to_ascii_lowercase());
                }
            }
        }
        let primary_label = obj
            .get("label")
            .and_then(JsonValue::as_str)
            .map(|s| s.to_ascii_lowercase())
            .or_else(|| labels.first().cloned())
            .unwrap_or_else(|| "general".to_string());

        let mut rec = IndexMap::new();
        rec.insert("number".to_string(), ForthicValue::Int(number));
        rec.insert("title".to_string(), ForthicValue::String(title));
        rec.insert("state".to_string(), ForthicValue::String(state.to_string()));
        rec.insert("author".to_string(), ForthicValue::String(author));
        rec.insert("label".to_string(), ForthicValue::String(primary_label));
        rec.insert(
            "labels".to_string(),
            ForthicValue::Array(labels.into_iter().map(ForthicValue::String).collect()),
        );
        rec.insert("body".to_string(), ForthicValue::String(body));
        rec.insert("url".to_string(), ForthicValue::String(url));
        out.push(ForthicValue::Record(rec));
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_github_repo_accepts_valid_and_rejects_injection() {
        assert!(validate_github_repo("forthic/forthic-rs").is_ok());
        assert!(validate_github_repo("org_1/repo.v2-beta").is_ok());

        for bad in [
            "",
            "no-slash",
            "a/b/c",
            "../etc/passwd",
            "owner/..name",
            "owner/repo?per_page=100",
            "owner/repo#frag",
            "owner/repo name",
            "./repo",
            "owner/.",
        ] {
            assert!(
                validate_github_repo(bad).is_err(),
                "expected repo '{bad}' to be rejected"
            );
        }
    }
}
