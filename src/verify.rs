//! Static pre-flight policy model and capability verifier for Forthic v1.0.
//!
//! [`Policy`] defines the capability envelope, allowed host modules, and
//! forbidden tag rules (including the built-in lethal-trifecta guard) that a
//! [`crate::CompiledProgram`] must satisfy before a single word executes.

use crate::interpreter::CompiledProgram;
use crate::module::Word;
use crate::policy::{Capability, CapabilitySet, StackType};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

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
            Capability::FsDelete(req) => self.capabilities.iter().any(|allowed| match allowed {
                Capability::FsDelete(allow_path) => path_matches_prefix(req, allow_path),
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
    git_read: Vec<String>,
    #[serde(default)]
    fs_write: Vec<String>,
    #[serde(default)]
    fs_delete: Vec<String>,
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
        self.git_read.extend(other.git_read);
        self.fs_write.extend(other.fs_write);
        self.fs_delete.extend(other.fs_delete);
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
        if !self.git_read.is_empty() {
            target.insert(Capability::ProcessExec("git".to_string()));
            for p in self.git_read {
                target.insert(Capability::FsRead(PathBuf::from(p)));
            }
        }
        for p in self.fs_write {
            target.insert(Capability::FsWrite(PathBuf::from(p)));
        }
        for p in self.fs_delete {
            target.insert(Capability::FsDelete(PathBuf::from(p)));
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

// ========================================
// Static Pre-Flight Verifier
// ========================================

/// Structured policy or static-analysis violation detected by [`verify`]
/// before a single word executes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum VerifyViolation {
    /// `# requires:` declared a host module not in `policy.modules`.
    DisallowedModule {
        module: String,
        allowed: Vec<String>,
        hint: String,
    },
    /// A word (or nested block/definition) requires a capability outside `policy.capabilities`.
    DisallowedCapability {
        word: String,
        capability: Capability,
        hint: String,
    },
    /// Two mutually forbidden policy tags both appear in the program.
    ForbiddenTagPair {
        tag_a: String,
        tag_b: String,
        hint: String,
    },
    /// Built-in lethal-trifecta guard: `untrusted:input` combined with sensitive
    /// reads, unauthorized network egress, or `secret:read` / `net:egress` tags.
    LethalTrifecta { reason: String, hint: String },
    /// Static stack underflow: a word requires more stack inputs than available.
    StackUnderflow {
        word: String,
        expected: usize,
        available: usize,
        hint: String,
    },
    /// Static stack type mismatch: a known stack type conflicts with a word's signature.
    StackTypeMismatch {
        word: String,
        arg_index: usize,
        expected: StackType,
        found: StackType,
        hint: String,
    },
}

impl VerifyViolation {
    /// Short 1-line description for summary headers.
    pub fn short_reason(&self) -> String {
        match self {
            VerifyViolation::DisallowedModule { module, .. } => {
                format!("disallowed module '{module}'")
            }
            VerifyViolation::DisallowedCapability {
                word, capability, ..
            } => format!(
                "word '{word}' requires disallowed {}",
                format_capability(capability)
            ),
            VerifyViolation::ForbiddenTagPair { tag_a, tag_b, .. } => {
                format!("forbidden tag combination [{tag_a}] + [{tag_b}]")
            }
            VerifyViolation::LethalTrifecta { reason, .. } => {
                format!("lethal trifecta: {reason}")
            }
            VerifyViolation::StackUnderflow {
                word,
                expected,
                available,
                ..
            } => format!(
                "stack underflow at '{word}' (needs {expected}, has {available})"
            ),
            VerifyViolation::StackTypeMismatch {
                word,
                expected,
                found,
                ..
            } => format!(
                "type mismatch at '{word}' (expected {expected:?}, found {found:?})"
            ),
        }
    }

    /// LLM-guiding fix hint for this violation.
    pub fn hint(&self) -> &str {
        match self {
            VerifyViolation::DisallowedModule { hint, .. }
            | VerifyViolation::DisallowedCapability { hint, .. }
            | VerifyViolation::ForbiddenTagPair { hint, .. }
            | VerifyViolation::LethalTrifecta { hint, .. }
            | VerifyViolation::StackUnderflow { hint, .. }
            | VerifyViolation::StackTypeMismatch { hint, .. } => hint,
        }
    }
}

impl fmt::Display for VerifyViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} — hint: {}", self.short_reason(), self.hint())
    }
}

/// Complete pre-flight verification report returned by [`verify`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyReport {
    pub ok: bool,
    /// Screenshot-worthy 1-line plain-English summary (`VERIFIED: ...` or `BLOCKED: ...`).
    pub summary: String,
    pub requires: Vec<String>,
    pub capabilities: CapabilitySet,
    pub tags: BTreeSet<String>,
    pub violations: Vec<VerifyViolation>,
}

/// Format a single [`Capability`] in concise plain English for pre-flight summaries.
pub fn format_capability(cap: &Capability) -> String {
    match cap {
        Capability::FsRead(p) => format!("fs.read({})", p.display()),
        Capability::FsWrite(p) => format!("fs.write({})", p.display()),
        Capability::FsDelete(p) => format!("fs.delete({})", p.display()),
        Capability::Net(host) => format!("net({host})"),
        Capability::LlmAsk => "llm.ask".to_string(),
        Capability::ProcessExec(cmd) => format!("exec({cmd})"),
        Capability::Stdout => "stdout".to_string(),
        Capability::Meta => "meta".to_string(),
        Capability::Custom(s) => format!("custom({s})"),
    }
}

/// Statically verify a [`CompiledProgram`] against a [`Policy`] before
/// executing a single word.
///
/// Checks:
/// 1. `# requires:` ⊆ `policy.modules`
/// 2. Functorial capability union `V(program)` across top-level words,
///    `DefinitionWord`s, and nested `( ... )` `CompiledBlock`s (including
///    blocks passed to higher-order words like `MAP`, `FILTER`, `EACH`,
///    `REDUCE`, `IF`, `WHEN`) satisfies `policy.allows_capability`
/// 3. `policy.forbidden_tag_pairs` and built-in lethal-trifecta rules
/// 4. Static `StackEffect` arity/underflow and gradual type checks
pub fn verify(program: &CompiledProgram, policy: &Policy) -> VerifyReport {
    verify_with_initial_stack(program, policy, &[])
}

/// Statically verify a [`CompiledProgram`] against a [`Policy`] given an initial
/// stack of known [`StackType`]s (used by the persistent-stack interactive REPL).
pub fn verify_with_initial_stack(
    program: &CompiledProgram,
    policy: &Policy,
    initial_stack: &[StackType],
) -> VerifyReport {
    let mut violations = Vec::new();

    // 1. Check `# requires:` against `policy.modules`
    let allowed_mods: Vec<String> = policy.modules.iter().cloned().collect();
    for module in &program.requires {
        if !policy.modules.contains(module) {
            let hint = if allowed_mods.is_empty() {
                format!(
                    "Remove '{module}' from `# requires:` or add it to `modules = [...]` in the policy."
                )
            } else {
                format!(
                    "Allowed modules are [{}]; remove '{module}' or add it to the policy.",
                    allowed_mods.join(", ")
                )
            };
            violations.push(VerifyViolation::DisallowedModule {
                module: module.clone(),
                allowed: allowed_mods.clone(),
                hint,
            });
        }
    }

    // 2. Collect V(program) capabilities & tags across top-level words,
    //    nested static `( ... )` blocks, and user-defined words.
    let mut all_caps = CapabilitySet::empty();
    let mut all_tags = BTreeSet::new();
    // Track the first word that introduced each capability for clear diagnostics.
    let mut cap_origin: BTreeMap<Capability, String> = BTreeMap::new();

    let mut collect_word = |w: &Arc<dyn Word>| {
        let caps = w.capabilities();
        for cap in caps.iter() {
            cap_origin
                .entry(cap.clone())
                .or_insert_with(|| w.name().to_string());
        }
        all_caps.extend_from(&caps);
        all_tags.extend(w.properties().tags);
    };

    for w in &program.words {
        collect_word(w);
    }
    for def in &program.definitions {
        let caps = def.capabilities();
        for cap in caps.iter() {
            cap_origin
                .entry(cap.clone())
                .or_insert_with(|| def.name().to_string());
        }
        all_caps.extend_from(&caps);
        all_tags.extend(def.properties().tags);
    }

    // 3. Check every capability against `policy.allows_capability`
    for cap in all_caps.iter() {
        if !policy.allows_capability(cap) {
            let word = cap_origin
                .get(cap)
                .cloned()
                .unwrap_or_else(|| "<program>".to_string());
            let cap_str = format_capability(cap);
            violations.push(VerifyViolation::DisallowedCapability {
                word: word.clone(),
                capability: cap.clone(),
                hint: format!(
                    "Word '{word}' requires {cap_str}, which is outside the policy allowlist. Remove '{word}', narrow its target, or grant {cap_str} in policy."
                ),
            });
        }
    }

    // 4. Check explicit `forbidden_tag_pairs`
    for (tag_a, tag_b) in &policy.forbidden_tag_pairs {
        if all_tags.contains(tag_a) && all_tags.contains(tag_b) {
            violations.push(VerifyViolation::ForbiddenTagPair {
                tag_a: tag_a.clone(),
                tag_b: tag_b.clone(),
                hint: format!(
                    "Policy forbids combining [{tag_a}] and [{tag_b}] in the same pipeline. Split the workflow or remove one of the tagged words."
                ),
            });
        }
    }

    // 5. Built-in lethal-trifecta guard:
    //    `untrusted:input` combined with `secret:read`, `net:egress`,
    //    unauthorized `FsRead`, or unauthorized `Net`.
    if policy.enforce_lethal_trifecta && all_tags.contains("untrusted:input") {
        if all_tags.contains("secret:read") {
            violations.push(VerifyViolation::LethalTrifecta {
                reason: "`untrusted:input` combined with `secret:read`".to_string(),
                hint: "Do not read secrets in a pipeline that ingests untrusted input."
                    .to_string(),
            });
        }
        if all_tags.contains("net:egress") {
            violations.push(VerifyViolation::LethalTrifecta {
                reason: "`untrusted:input` combined with `net:egress`".to_string(),
                hint: "Do not exfiltrate data via network egress in a pipeline that ingests untrusted input.".to_string(),
            });
        }
        for cap in all_caps.iter() {
            match cap {
                Capability::FsRead(path) if !policy.allows_capability(cap) => {
                    violations.push(VerifyViolation::LethalTrifecta {
                        reason: format!(
                            "`untrusted:input` combined with unauthorized fs.read({})",
                            path.display()
                        ),
                        hint: "Untrusted input cannot be combined with reads outside the policy filesystem allowlist.".to_string(),
                    });
                }
                Capability::Net(host) if !policy.allows_capability(cap) => {
                    violations.push(VerifyViolation::LethalTrifecta {
                        reason: format!(
                            "`untrusted:input` combined with unauthorized net({host})"
                        ),
                        hint: "Untrusted input cannot be combined with network access outside the policy host allowlist.".to_string(),
                    });
                }
                _ => {}
            }
        }
    }

    // 6. Static `StackEffect` arity/underflow & gradual type check
    check_stack_effects(&program.words, initial_stack, &mut violations);

    // 7. Build crisp 1-line summary
    let ok = violations.is_empty();
    let summary = if ok {
        format_verified_summary(&all_caps, &all_tags)
    } else {
        let first = violations[0].short_reason();
        let hint = violations[0].hint();
        if hint.is_empty() {
            format!("BLOCKED: {} violation(s) — {first}", violations.len())
        } else {
            format!(
                "BLOCKED: {} violation(s) — {first} (hint: {hint})",
                violations.len()
            )
        }
    };

    VerifyReport {
        ok,
        summary,
        requires: program.requires.clone(),
        capabilities: all_caps,
        tags: all_tags,
        violations,
    }
}

fn format_verified_summary(caps: &CapabilitySet, tags: &BTreeSet<String>) -> String {
    if caps.is_empty() && tags.is_empty() {
        return "VERIFIED: pure (no capabilities)".to_string();
    }

    let mut parts: Vec<String> = caps.iter().map(format_capability).collect();
    if parts.is_empty() {
        parts.push("pure".to_string());
    }
    let body = parts.join(", ");
    if tags.is_empty() {
        format!("VERIFIED: {body}")
    } else {
        let tag_list: Vec<&str> = tags.iter().map(String::as_str).collect();
        format!("VERIFIED: {body} [{}]", tag_list.join(", "))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SymItem {
    Type(StackType),
    ArrayMarker,
    RecordMarker,
}

fn check_stack_effects(
    words: &[Arc<dyn Word>],
    initial_stack: &[StackType],
    violations: &mut Vec<VerifyViolation>,
) {
    let mut stack: Vec<SymItem> = initial_stack.iter().copied().map(SymItem::Type).collect();
    let mut known_depth = true;

    for w in words {
        let name = w.name();

        // Collection opening/closing markers
        if name == "[" || name == "<start_array_token>" {
            stack.push(SymItem::ArrayMarker);
            continue;
        }
        if name == "{" || name == "<start_record_token>" {
            stack.push(SymItem::RecordMarker);
            continue;
        }
        if name == "]" {
            match stack.iter().rposition(|it| *it == SymItem::ArrayMarker) {
                Some(pos) => {
                    stack.truncate(pos);
                    stack.push(SymItem::Type(StackType::List));
                }
                None => {
                    if known_depth {
                        violations.push(VerifyViolation::StackUnderflow {
                            word: "]".to_string(),
                            expected: 1,
                            available: 0,
                            hint: "Unmatched ']' with no opening '[' on the stack.".to_string(),
                        });
                    }
                    stack.push(SymItem::Type(StackType::List));
                }
            }
            continue;
        }
        if name == "}" {
            match stack.iter().rposition(|it| *it == SymItem::RecordMarker) {
                Some(pos) => {
                    stack.truncate(pos);
                    stack.push(SymItem::Type(StackType::Record));
                }
                None => {
                    if known_depth {
                        violations.push(VerifyViolation::StackUnderflow {
                            word: "}".to_string(),
                            expected: 1,
                            available: 0,
                            hint: "Unmatched '}' with no opening '{' on the stack.".to_string(),
                        });
                    }
                    stack.push(SymItem::Type(StackType::Record));
                }
            }
            continue;
        }

        let sig = w.signature();

        // Conservative fallback for words without an explicit/doc signature
        // (e.g. user-defined DefinitionWords) or variadic inputs.
        if sig.variadic_input
            || (sig.inputs.is_empty() && sig.outputs.is_empty() && w.doc().is_none())
        {
            known_depth = false;
            for out in &sig.outputs {
                stack.push(SymItem::Type(*out));
            }
            continue;
        }

        // Count available items above the nearest open collection marker
        let marker_floor = stack
            .iter()
            .rposition(|it| matches!(it, SymItem::ArrayMarker | SymItem::RecordMarker))
            .map(|p| p + 1)
            .unwrap_or(0);
        let available = stack.len() - marker_floor;

        if !sig.inputs.is_empty() {
            if known_depth && available < sig.inputs.len() {
                let expected_desc: Vec<String> =
                    sig.inputs.iter().map(|t| format!("{t:?}")).collect();
                let mut hint = format!(
                    "Word '{name}' expects {} stack input(s) ({}), but only {available} value(s) are available.",
                    sig.inputs.len(),
                    expected_desc.join(", ")
                );
                if name == "IF" && sig.inputs.len() == 3 && available == 2 {
                    hint.push_str(" For a 1-branch conditional use WHEN: cond ( action ) WHEN.");
                }
                violations.push(VerifyViolation::StackUnderflow {
                    word: name.to_string(),
                    expected: sig.inputs.len(),
                    available,
                    hint,
                });
                // Pop whatever is available above the marker and continue
                stack.truncate(marker_floor);
            } else if available >= sig.inputs.len() {
                let start = stack.len() - sig.inputs.len();
                let popped: Vec<SymItem> = stack.drain(start..).collect();
                for (idx, (expected_ty, item)) in sig.inputs.iter().zip(popped.iter()).enumerate() {
                    if let SymItem::Type(found_ty) = item {
                        if name == "+" && *found_ty == StackType::Str {
                            violations.push(VerifyViolation::StackTypeMismatch {
                                word: name.to_string(),
                                arg_index: idx,
                                expected: StackType::Float,
                                found: *found_ty,
                                hint: "'+' is math-only; for string concatenation use [s1 s2] \"\" JOIN or INTERPOLATE."
                                    .to_string(),
                            });
                            continue;
                        }
                        if *expected_ty != StackType::Any
                            && *found_ty != StackType::Any
                            && *expected_ty != *found_ty
                        {
                            let mut hint = format!(
                                "Argument {} of '{name}' expects {:?}, but found {:?} on the stack.",
                                idx + 1,
                                expected_ty,
                                found_ty
                            );
                            if name == "GLUE"
                                && *expected_ty == StackType::Record
                                && *found_ty == StackType::List
                            {
                                hint.push_str(" For joining strings use JOIN; GLUE merges two records.");
                            }
                            violations.push(VerifyViolation::StackTypeMismatch {
                                word: name.to_string(),
                                arg_index: idx,
                                expected: *expected_ty,
                                found: *found_ty,
                                hint,
                            });
                        }
                    }
                }
            } else {
                // !known_depth: conservatively drain available above marker
                stack.truncate(marker_floor);
            }
        }

        for out in &sig.outputs {
            stack.push(SymItem::Type(*out));
        }
    }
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
