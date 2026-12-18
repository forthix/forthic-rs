//! Static pre-flight policy model and capability verifier for Forthic v1.0.
//!
//! [`Policy`] defines the capability envelope, allowed host modules, and
//! forbidden tag rules (including the built-in lethal-trifecta guard) that a
//! [`crate::CompiledProgram`] must satisfy before a single word executes.

use crate::policy::{Capability, CapabilitySet};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// Pre-flight execution policy loaded from TOML or constructed programmatically.
///
/// Governs:
/// - Allowed host modules (`modules`, checked against `# requires:`)
/// - Allowed effect capabilities (`capabilities`, with prefix-aware `FsRead`/`FsWrite`
///   path matching and exact/wildcard `Net` host matching)
/// - Forbidden tag pairs (`forbidden_tag_pairs`, e.g. `("untrusted:input", "secret:read")`)
/// - Built-in lethal-trifecta guard (`enforce_lethal_trifecta`, enabled by default)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    pub modules: BTreeSet<String>,
    pub capabilities: CapabilitySet,
    pub forbidden_tag_pairs: Vec<(String, String)>,
    pub enforce_lethal_trifecta: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Self::new()
    }
}

impl Policy {
    /// Create a default-deny policy with `enforce_lethal_trifecta = true`.
    pub fn new() -> Self {
        Self {
            modules: BTreeSet::new(),
            capabilities: CapabilitySet::empty(),
            forbidden_tag_pairs: Vec::new(),
            enforce_lethal_trifecta: true,
        }
    }

    pub fn with_module(mut self, module: impl Into<String>) -> Self {
        self.modules.insert(module.into());
        self
    }

    pub fn with_modules<I, S>(mut self, modules: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.modules.extend(modules.into_iter().map(Into::into));
        self
    }

    pub fn with_capability(mut self, cap: Capability) -> Self {
        self.capabilities.insert(cap);
        self
    }

    pub fn with_capabilities<I>(mut self, caps: I) -> Self
    where
        I: IntoIterator<Item = Capability>,
    {
        for cap in caps {
            self.capabilities.insert(cap);
        }
        self
    }

    pub fn with_forbidden_tag_pair(
        mut self,
        tag_a: impl Into<String>,
        tag_b: impl Into<String>,
    ) -> Self {
        self.forbidden_tag_pairs
            .push((tag_a.into(), tag_b.into()));
        self
    }

    pub fn with_lethal_trifecta(mut self, enforce: bool) -> Self {
        self.enforce_lethal_trifecta = enforce;
        self
    }

    /// Parse a [`Policy`] from a TOML string.
    ///
    /// Supports both a nested `[capabilities]` table and flat top-level
    /// capability fields (`fs_read`, `fs_write`, `net`, `llm_ask`,
    /// `process_exec`, `stdout`, `meta`, `custom`). Unknown keys are rejected
    /// so typos in policy files fail loudly.
    ///
    /// # Example
    /// ```
    /// use forthic::verify::Policy;
    ///
    /// let policy = Policy::from_toml(r#"
    ///     modules = ["git", "github", "fs", "llm"]
    ///     forbidden_tag_pairs = [["untrusted:input", "secret:read"]]
    ///
    ///     [capabilities]
    ///     fs_read = ["."]
    ///     fs_write = ["reports/"]
    ///     net = ["api.github.com"]
    ///     llm_ask = true
    ///     process_exec = ["git"]
    /// "#).unwrap();
    /// assert!(policy.modules.contains("git"));
    /// ```
    pub fn from_toml(input: &str) -> Result<Self, String> {
        let raw: RawPolicyToml =
            toml::from_str(input).map_err(|e| format!("Invalid policy TOML: {e}"))?;

        let mut policy = Policy {
            modules: raw.modules.into_iter().collect(),
            capabilities: CapabilitySet::empty(),
            forbidden_tag_pairs: Vec::new(),
            enforce_lethal_trifecta: raw.enforce_lethal_trifecta.unwrap_or(true),
        };

        for (idx, pair) in raw.forbidden_tag_pairs.into_iter().enumerate() {
            if pair.len() != 2 {
                return Err(format!(
                    "Invalid policy TOML: forbidden_tag_pairs[{idx}] must have exactly 2 tags, got {}",
                    pair.len()
                ));
            }
            let mut it = pair.into_iter();
            let a = it.next().unwrap();
            let b = it.next().unwrap();
            if a.trim().is_empty() || b.trim().is_empty() {
                return Err(format!(
                    "Invalid policy TOML: forbidden_tag_pairs[{idx}] contains an empty tag"
                ));
            }
            policy.forbidden_tag_pairs.push((a, b));
        }

        // Collect capabilities from both top-level flat fields and optional [capabilities] table.
        let mut caps = raw.flat_caps;
        if let Some(nested) = raw.capabilities {
            caps.merge(nested);
        }
        caps.apply_into(&mut policy.capabilities);

        Ok(policy)
    }

    /// Return `true` if `cap` is permitted by this policy's capability allowlist.
    ///
    /// - `FsRead(path)` / `FsWrite(path)`: normalized, component-based prefix match
    ///   (e.g., `reports/briefing.md` matches `reports/`, while `../secrets` and
    ///   `~/.ssh/id_rsa` are rejected).
    /// - `Net(host)`: exact or wildcard subdomain match (`api.github.com` matches
    ///   `api.github.com` or `*.github.com`; `*` matches any host).
    /// - `ProcessExec(cmd)` / `Custom(s)`: exact match or `"*"`.
    /// - `LlmAsk` / `Stdout` / `Meta`: exact presence in `self.capabilities`.
    pub fn allows_capability(&self, cap: &Capability) -> bool {
        match cap {
            Capability::FsRead(req) => self.capabilities.iter().any(|allowed| match allowed {
                Capability::FsRead(allow_path) => path_matches_prefix(req, allow_path),
                _ => false,
            }),
            Capability::FsWrite(req) => self.capabilities.iter().any(|allowed| match allowed {
                Capability::FsWrite(allow_path) => path_matches_prefix(req, allow_path),
                _ => false,
            }),
            Capability::Net(req_host) => self.capabilities.iter().any(|allowed| match allowed {
                Capability::Net(allow_host) => host_matches(req_host, allow_host),
                _ => false,
            }),
            Capability::ProcessExec(req_cmd) => {
                self.capabilities.iter().any(|allowed| match allowed {
                    Capability::ProcessExec(allow_cmd) => {
                        allow_cmd == "*" || allow_cmd == req_cmd
                    }
                    _ => false,
                })
            }
            Capability::Custom(req_name) => {
                self.capabilities.iter().any(|allowed| match allowed {
                    Capability::Custom(allow_name) => allow_name == "*" || allow_name == req_name,
                    _ => false,
                })
            }
            Capability::LlmAsk | Capability::Stdout | Capability::Meta => {
                self.capabilities.contains(cap)
            }
        }
    }
}

// ========================================
// TOML Deserialization Schema
// ========================================

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCapabilitiesToml {
    #[serde(default)]
    fs_read: Vec<String>,
    #[serde(default)]
    fs_write: Vec<String>,
    #[serde(default)]
    net: Vec<String>,
    #[serde(default)]
    llm_ask: bool,
    #[serde(default)]
    process_exec: Vec<String>,
    #[serde(default)]
    stdout: bool,
    #[serde(default)]
    meta: bool,
    #[serde(default)]
    custom: Vec<String>,
}

impl RawCapabilitiesToml {
    fn merge(&mut self, other: Self) {
        self.fs_read.extend(other.fs_read);
        self.fs_write.extend(other.fs_write);
        self.net.extend(other.net);
        self.llm_ask = self.llm_ask || other.llm_ask;
        self.process_exec.extend(other.process_exec);
        self.stdout = self.stdout || other.stdout;
        self.meta = self.meta || other.meta;
        self.custom.extend(other.custom);
    }

    fn apply_into(self, target: &mut CapabilitySet) {
        for p in self.fs_read {
            target.insert(Capability::FsRead(PathBuf::from(p)));
        }
        for p in self.fs_write {
            target.insert(Capability::FsWrite(PathBuf::from(p)));
        }
        for h in self.net {
            target.insert(Capability::Net(h));
        }
        if self.llm_ask {
            target.insert(Capability::LlmAsk);
        }
        for cmd in self.process_exec {
            target.insert(Capability::ProcessExec(cmd));
        }
        if self.stdout {
            target.insert(Capability::Stdout);
        }
        if self.meta {
            target.insert(Capability::Meta);
        }
        for c in self.custom {
            target.insert(Capability::Custom(c));
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicyToml {
    #[serde(default)]
    modules: Vec<String>,
    #[serde(default)]
    forbidden_tag_pairs: Vec<Vec<String>>,
    #[serde(default)]
    enforce_lethal_trifecta: Option<bool>,
    #[serde(default)]
    capabilities: Option<RawCapabilitiesToml>,
    #[serde(flatten)]
    flat_caps: RawCapabilitiesToml,
}

// ========================================
// Path & Host Matching Helpers
// ========================================

#[derive(Debug, PartialEq, Eq)]
enum NormalizedPath {
    Absolute {
        escaped: bool,
        parts: Vec<OsString>,
    },
    Home {
        escaped: bool,
        parts: Vec<OsString>,
    },
    Relative {
        parent_ups: usize,
        parts: Vec<OsString>,
    },
}

/// Lexically normalize a path without touching the filesystem.
///
/// Resolves `.` and `..` components, tracks `..` escapes past the base, and
/// distinguishes `~`-rooted home paths from relative paths so `~/.ssh` never
/// matches `.`.
fn normalize_path(path: &Path) -> NormalizedPath {
    let mut components = path.components().peekable();

    match components.peek() {
        Some(Component::RootDir) | Some(Component::Prefix(_)) => {
            let mut parts = Vec::new();
            let mut escaped = false;
            for comp in components {
                match comp {
                    Component::RootDir | Component::Prefix(_) | Component::CurDir => {}
                    Component::Normal(seg) => parts.push(seg.to_os_string()),
                    Component::ParentDir => {
                        if parts.pop().is_none() {
                            escaped = true;
                        }
                    }
                }
            }
            NormalizedPath::Absolute { escaped, parts }
        }
        Some(Component::Normal(first)) if *first == "~" => {
            components.next(); // consume "~"
            let mut parts = Vec::new();
            let mut escaped = false;
            for comp in components {
                match comp {
                    Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
                    Component::Normal(seg) => parts.push(seg.to_os_string()),
                    Component::ParentDir => {
                        if parts.pop().is_none() {
                            escaped = true;
                        }
                    }
                }
            }
            NormalizedPath::Home { escaped, parts }
        }
        _ => {
            let mut parent_ups = 0usize;
            let mut parts = Vec::new();
            for comp in components {
                match comp {
                    Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
                    Component::Normal(seg) => parts.push(seg.to_os_string()),
                    Component::ParentDir => {
                        if parts.pop().is_none() {
                            parent_ups += 1;
                        }
                    }
                }
            }
            NormalizedPath::Relative { parent_ups, parts }
        }
    }
}

/// Component-aware prefix check for `FsRead` / `FsWrite` capability paths.
///
/// - `allowed == "*"` allows any path.
/// - `reports/briefing.md` matches `reports/` or `reports`.
/// - `reports-evil/a.md` does NOT match `reports/`.
/// - `reports/../secrets` and `../secrets` and `~/.ssh/id_rsa` do NOT match `.` or `reports/`.
pub fn path_matches_prefix(requested: &Path, allowed: &Path) -> bool {
    if allowed == Path::new("*") {
        return true;
    }

    let req = normalize_path(requested);
    let allow = normalize_path(allowed);

    match (req, allow) {
        (
            NormalizedPath::Absolute {
                escaped: req_esc,
                parts: req_parts,
            },
            NormalizedPath::Absolute {
                escaped: allow_esc,
                parts: allow_parts,
            },
        ) => !req_esc && !allow_esc && req_parts.starts_with(&allow_parts),
        (
            NormalizedPath::Home {
                escaped: req_esc,
                parts: req_parts,
            },
            NormalizedPath::Home {
                escaped: allow_esc,
                parts: allow_parts,
            },
        ) => !req_esc && !allow_esc && req_parts.starts_with(&allow_parts),
        (
            NormalizedPath::Relative {
                parent_ups: req_ups,
                parts: req_parts,
            },
            NormalizedPath::Relative {
                parent_ups: allow_ups,
                parts: allow_parts,
            },
        ) => req_ups == allow_ups && req_parts.starts_with(&allow_parts),
        _ => false,
    }
}

/// Exact or wildcard subdomain host matching for `Capability::Net`.
///
/// - `"*"` matches any non-empty host.
/// - `"api.github.com"` matches `"api.github.com"` (case-insensitive).
/// - `"*.github.com"` matches `"api.github.com"` and `"a.b.github.com"`,
///   but NOT `"github.com"` or `"evilgithub.com"`.
pub fn host_matches(requested: &str, allowed: &str) -> bool {
    let req = requested.trim().to_ascii_lowercase();
    let allow = allowed.trim().to_ascii_lowercase();

    if req.is_empty() || allow.is_empty() {
        return false;
    }
    if allow == "*" {
        return true;
    }
    if req == allow {
        return true;
    }
    if let Some(domain) = allow.strip_prefix("*.") {
        if domain.is_empty() {
            return false;
        }
        let suffix = format!(".{domain}");
        if let Some(prefix) = req.strip_suffix(&suffix) {
            return !prefix.is_empty() && !prefix.ends_with('.');
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_path_prefix_matching() {
        // Basic relative prefix matching
        assert!(path_matches_prefix(
            Path::new("reports/release-brief.md"),
            Path::new("reports/")
        ));
        assert!(path_matches_prefix(
            Path::new("reports/sub/a.md"),
            Path::new("reports")
        ));
        assert!(path_matches_prefix(
            Path::new("./reports/release-brief.md"),
            Path::new("reports/")
        ));
        assert!(path_matches_prefix(
            Path::new("reports"),
            Path::new("reports/")
        ));

        // Component boundary: "reports-evil" must NOT match "reports/"
        assert!(!path_matches_prefix(
            Path::new("reports-evil/a.md"),
            Path::new("reports/")
        ));

        // Traversal & home escapes must NOT match "." or "reports/"
        assert!(!path_matches_prefix(
            Path::new("reports/../secrets/key.txt"),
            Path::new("reports/")
        ));
        assert!(!path_matches_prefix(
            Path::new("../secrets/key.txt"),
            Path::new(".")
        ));
        assert!(!path_matches_prefix(
            Path::new("~/.ssh/id_rsa"),
            Path::new(".")
        ));
        assert!(!path_matches_prefix(
            Path::new("/etc/passwd"),
            Path::new(".")
        ));

        // Current dir "." allows normal relative paths inside "."
        assert!(path_matches_prefix(
            Path::new("src/main.rs"),
            Path::new(".")
        ));
        assert!(path_matches_prefix(Path::new("."), Path::new(".")));

        // Absolute paths
        assert!(path_matches_prefix(
            Path::new("/tmp/work/out.md"),
            Path::new("/tmp/work")
        ));
        assert!(!path_matches_prefix(
            Path::new("/tmp/work/../other/out.md"),
            Path::new("/tmp/work")
        ));

        // Explicit wildcard
        assert!(path_matches_prefix(
            Path::new("/anywhere/file.txt"),
            Path::new("*")
        ));
    }

    #[test]
    fn test_host_matching() {
        assert!(host_matches("api.github.com", "api.github.com"));
        assert!(host_matches("API.GITHUB.COM", "api.github.com"));
        assert!(!host_matches("evil.com", "api.github.com"));

        // Wildcard subdomain
        assert!(host_matches("api.github.com", "*.github.com"));
        assert!(host_matches("uploads.api.github.com", "*.github.com"));
        assert!(!host_matches("github.com", "*.github.com"));
        assert!(!host_matches("evilgithub.com", "*.github.com"));
        assert!(!host_matches(".github.com", "*.github.com"));

        // Global wildcard
        assert!(host_matches("anything.example.org", "*"));
        assert!(!host_matches("", "*"));
    }

    #[test]
    fn test_policy_from_toml_nested_and_allows() {
        let policy = Policy::from_toml(
            r#"
            modules = ["git", "github", "fs", "llm"]
            forbidden_tag_pairs = [["untrusted:input", "secret:read"]]

            [capabilities]
            fs_read = ["."]
            fs_write = ["reports/"]
            net = ["api.github.com", "*.githubusercontent.com"]
            llm_ask = true
            process_exec = ["git"]
            stdout = true
            "#,
        )
        .unwrap();

        assert!(policy.modules.contains("git"));
        assert!(policy.modules.contains("github"));
        assert!(policy.enforce_lethal_trifecta);
        assert_eq!(
            policy.forbidden_tag_pairs,
            vec![("untrusted:input".to_string(), "secret:read".to_string())]
        );

        assert!(policy.allows_capability(&Capability::FsRead(PathBuf::from("src/lib.rs"))));
        assert!(!policy.allows_capability(&Capability::FsRead(PathBuf::from("~/.ssh/id_rsa"))));
        assert!(!policy.allows_capability(&Capability::FsRead(PathBuf::from("../secrets"))));

        assert!(policy.allows_capability(&Capability::FsWrite(PathBuf::from(
            "reports/release-brief.md"
        ))));
        assert!(!policy.allows_capability(&Capability::FsWrite(PathBuf::from("src/lib.rs"))));

        assert!(policy.allows_capability(&Capability::Net("api.github.com".to_string())));
        assert!(policy.allows_capability(&Capability::Net("raw.githubusercontent.com".to_string())));
        assert!(!policy.allows_capability(&Capability::Net("evil.example.com".to_string())));

        assert!(policy.allows_capability(&Capability::LlmAsk));
        assert!(policy.allows_capability(&Capability::ProcessExec("git".to_string())));
        assert!(!policy.allows_capability(&Capability::ProcessExec("curl".to_string())));
        assert!(policy.allows_capability(&Capability::Stdout));
        assert!(!policy.allows_capability(&Capability::Meta));
    }

    #[test]
    fn test_policy_from_toml_flat_and_errors() {
        let flat = Policy::from_toml(
            r#"
            modules = ["fs"]
            fs_read = ["data/"]
            enforce_lethal_trifecta = false
            "#,
        )
        .unwrap();
        assert!(!flat.enforce_lethal_trifecta);
        assert!(flat.allows_capability(&Capability::FsRead(PathBuf::from("data/a.json"))));

        // Unknown field must fail loudly
        let err = Policy::from_toml("fs_raed = ['.']").unwrap_err();
        assert!(err.contains("Invalid policy TOML"), "got: {err}");

        // Malformed forbidden_tag_pairs entry must fail loudly
        let err = Policy::from_toml(r#"forbidden_tag_pairs = [["only-one"]]"#).unwrap_err();
        assert!(err.contains("exactly 2 tags"), "got: {err}");
    }
}
