//! Day-1 Forthic v1.0 morphism metadata, capability algebra, and runtime hooks.
//!
//! Every `Word` in Forthic v1.0 carries machine-checkable metadata:
//! - [`StackEffect`] (`signature()`): gradual domain -> codomain stack types
//! - [`CapabilitySet`] (`capabilities()`): deterministic `BTreeSet<Capability>`
//! - [`WordProperties`] (`properties()`): algebraic/loss flags + extensible `tags`
//! - [`LiftingMeta`] (`lifting()`): resonant description, canonical examples, flow pattern
//!
//! Execution is governed by synchronous, zero-overhead-by-default hooks:
//! - [`ExecContext`] & [`ExecLimits`]: step/deadline/LLM budgets + `dry_run`
//! - [`PolicyHook`] & [`PolicyDecision`]: pre-word runtime allow/deny/approval gate
//! - [`TraceSink`] & [`TraceEvent`]: structured Per-Run Receipt emission

use crate::errors::ForthicError;
use crate::module::Word;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

// ========================================
// 1. Stack Signatures (Domain -> Codomain)
// ========================================

/// Gradual stack value type for static arity and type verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum StackType {
    Any,
    Str,
    Int,
    Float,
    Bool,
    List,
    Record,
    Date,
    Time,
    DateTime,
    Duration,
    Block,
    Result,
}

/// Structured stack effect (`inputs -- outputs`) for a word.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackEffect {
    pub inputs: Vec<StackType>,
    pub outputs: Vec<StackType>,
    /// True if the word consumes a variable number of stack items (e.g. `]`, `}`).
    #[serde(default)]
    pub variadic_input: bool,
}

impl Default for StackEffect {
    fn default() -> Self {
        Self::new(Vec::new(), Vec::new())
    }
}

impl StackEffect {
    pub fn new(inputs: Vec<StackType>, outputs: Vec<StackType>) -> Self {
        Self {
            inputs,
            outputs,
            variadic_input: false,
        }
    }

    pub fn variadic(outputs: Vec<StackType>) -> Self {
        Self {
            inputs: Vec::new(),
            outputs,
            variadic_input: true,
        }
    }

    /// Parse a standard Forthic doc stack-effect string such as
    /// `"( container:any path:any -- value:any )"` into a structured [`StackEffect`].
    ///
    /// Optional bracketed arguments (e.g. `[options:WordOptions]`) are omitted
    /// from `inputs` so static arity checking never false-positives when optional
    /// arguments are not supplied.
    pub fn parse_doc(effect: &str) -> Option<Self> {
        let trimmed = effect.trim();
        let inner = trimmed
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(trimmed)
            .trim();
        let (lhs, rhs) = inner.split_once("--")?;

        let parse_side = |side: &str| -> (Vec<StackType>, bool) {
            let mut types = Vec::new();
            let mut variadic = false;
            for tok in side.split_whitespace() {
                // Skip optional arguments like `[options:WordOptions]`
                if tok.starts_with('[') && tok.ends_with(']') {
                    continue;
                }
                if tok == "..." || tok == "?" {
                    variadic = true;
                    continue;
                }
                if tok == "!" {
                    // Diverging / non-returning stack effect (e.g. FAIL)
                    continue;
                }
                let ty_str = tok.split_once(':').map(|(_, t)| t).unwrap_or(tok);
                types.push(parse_stack_type(ty_str));
            }
            (types, variadic)
        };

        let (inputs, variadic_input) = parse_side(lhs);
        let (outputs, _variadic_output) = parse_side(rhs);
        Some(Self {
            inputs,
            outputs,
            variadic_input,
        })
    }
}

fn parse_stack_type(raw: &str) -> StackType {
    let s = raw.trim().to_ascii_lowercase();
    if s.contains('|') {
        return StackType::Any;
    }
    if s.ends_with("[]") || s == "array" || s == "list" {
        return StackType::List;
    }
    match s.as_str() {
        "str" | "string" | "dot-symbol" | "dotsymbol" => StackType::Str,
        "int" | "integer" => StackType::Int,
        "float" => StackType::Float,
        "bool" | "boolean" => StackType::Bool,
        "record" | "rec" => StackType::Record,
        "date" => StackType::Date,
        "time" => StackType::Time,
        "datetime" | "zoneddatetime" => StackType::DateTime,
        "duration" => StackType::Duration,
        "block" => StackType::Block,
        "result" => StackType::Result,
        _ => StackType::Any,
    }
}

// ========================================
// 2. Capability Algebra
// ========================================

/// Typed effect capability. Maps 1-to-1 onto Linux Landlock allowlists today
/// and signed Capability Manifests tomorrow.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Capability {
    FsRead(PathBuf),
    FsWrite(PathBuf),
    FsDelete(PathBuf),
    Net(String),
    LlmAsk,
    ProcessExec(String),
    Stdout,
    Meta,
    Custom(String),
}

/// Deterministic, ordered set of capabilities (`V : Forthic -> Capabilities`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilitySet {
    caps: BTreeSet<Capability>,
}

impl CapabilitySet {
    /// Empty capability set (`∅`, pure word).
    pub fn empty() -> Self {
        Self {
            caps: BTreeSet::new(),
        }
    }

    /// Single capability set (`{cap}`).
    pub fn singleton(cap: Capability) -> Self {
        let mut caps = BTreeSet::new();
        caps.insert(cap);
        Self { caps }
    }

    pub fn insert(&mut self, cap: Capability) -> bool {
        self.caps.insert(cap)
    }

    pub fn is_empty(&self) -> bool {
        self.caps.is_empty()
    }

    pub fn len(&self) -> usize {
        self.caps.len()
    }

    pub fn contains(&self, cap: &Capability) -> bool {
        self.caps.contains(cap)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Capability> {
        self.caps.iter()
    }

    pub fn as_set(&self) -> &BTreeSet<Capability> {
        &self.caps
    }

    /// Functorial union: `(f g) V = (f V) ∪ (g V)`.
    pub fn union(&self, other: &Self) -> Self {
        Self {
            caps: self.caps.union(&other.caps).cloned().collect(),
        }
    }

    /// Extend this set in place with all capabilities from `other`.
    pub fn extend_from(&mut self, other: &Self) {
        self.caps.extend(other.caps.iter().cloned());
    }

    /// Policy check: `pipeline V ⊆ Policy`.
    pub fn is_subset(&self, other: &Self) -> bool {
        self.caps.is_subset(&other.caps)
    }
}

impl FromIterator<Capability> for CapabilitySet {
    fn from_iter<T: IntoIterator<Item = Capability>>(iter: T) -> Self {
        Self {
            caps: iter.into_iter().collect(),
        }
    }
}

// ========================================
// 3. Algebraic Properties & Policy Tags
// ========================================

/// Algebraic, loss, and policy-tag metadata for a word (Deck 25.23).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordProperties {
    pub pure: bool,
    pub idempotent: bool,
    pub lossy: bool,
    pub inverse_word: Option<String>,
    pub dropped_state: Option<String>,
    pub tags: BTreeSet<String>,
}

impl Default for WordProperties {
    fn default() -> Self {
        Self::pure()
    }
}

impl WordProperties {
    pub fn pure() -> Self {
        Self {
            pure: true,
            idempotent: false,
            lossy: false,
            inverse_word: None,
            dropped_state: None,
            tags: BTreeSet::new(),
        }
    }

    pub fn impure() -> Self {
        Self {
            pure: false,
            ..Self::pure()
        }
    }

    pub fn with_idempotent(mut self, idempotent: bool) -> Self {
        self.idempotent = idempotent;
        self
    }

    pub fn with_lossy(mut self, lossy: bool, dropped_state: Option<impl Into<String>>) -> Self {
        self.lossy = lossy;
        self.dropped_state = dropped_state.map(Into::into);
        self
    }

    pub fn with_inverse(mut self, inverse_word: impl Into<String>) -> Self {
        self.inverse_word = Some(inverse_word.into());
        self
    }

    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.insert(tag.into());
        self
    }

    pub fn with_tags<I, S>(mut self, tags: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.tags.extend(tags.into_iter().map(Into::into));
        self
    }

    /// Compose properties sequentially (`f ; g`):
    /// - `pure` is conjunction
    /// - `idempotent` is conjunction (conservative)
    /// - `lossy` is disjunction
    /// - `tags` is functorial union
    pub fn compose(&self, next: &Self) -> Self {
        let dropped_state = match (&self.dropped_state, &next.dropped_state) {
            (Some(a), Some(b)) => Some(format!("{a}; {b}")),
            (Some(a), None) => Some(a.clone()),
            (None, Some(b)) => Some(b.clone()),
            (None, None) => None,
        };
        Self {
            pure: self.pure && next.pure,
            idempotent: self.idempotent && next.idempotent,
            lossy: self.lossy || next.lossy,
            inverse_word: None,
            dropped_state,
            tags: self.tags.union(&next.tags).cloned().collect(),
        }
    }
}

// ========================================
// 4. Thin-Region Lifting Metadata
// ========================================

/// Metadata used by `fxsh` to auto-generate minimal lifted LLM prompts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiftingMeta {
    pub description: String,
    pub examples: Vec<String>,
    pub flow_pattern: Option<String>,
}

impl LiftingMeta {
    pub fn new(description: impl Into<String>) -> Self {
        Self {
            description: description.into(),
            examples: Vec::new(),
            flow_pattern: None,
        }
    }

    pub fn with_examples<I, S>(mut self, examples: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.examples = examples.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_flow_pattern(mut self, flow_pattern: impl Into<String>) -> Self {
        self.flow_pattern = Some(flow_pattern.into());
        self
    }
}

/// Complete 4-field metadata bundle carried by registered `ModuleWord`s.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordMetadata {
    pub signature: StackEffect,
    pub capabilities: CapabilitySet,
    pub properties: WordProperties,
    pub lifting: LiftingMeta,
}

// ========================================
// 5. Execution Context & Resource Limits
// ========================================

/// Resource budgets enforced synchronously inside the interpreter dispatch loop.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecLimits {
    pub max_steps: Option<usize>,
    pub deadline: Option<Instant>,
    pub max_llm_calls: Option<usize>,
}

/// Mutable per-run execution context (limits, counters, and `dry_run` preview mode).
#[derive(Debug, Clone, Default)]
pub struct ExecContext {
    pub limits: ExecLimits,
    pub dry_run: bool,
    steps: usize,
    llm_calls: usize,
}

impl ExecContext {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_limits(mut self, limits: ExecLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn with_dry_run(mut self, dry_run: bool) -> Self {
        self.dry_run = dry_run;
        self
    }

    pub fn steps(&self) -> usize {
        self.steps
    }

    pub fn llm_calls(&self) -> usize {
        self.llm_calls
    }

    pub fn reset_counters(&mut self) {
        self.steps = 0;
        self.llm_calls = 0;
    }

    /// Check limits before executing `word_name` and advance counters.
    pub fn check_and_record_step(
        &mut self,
        word_name: &str,
        capabilities: &CapabilitySet,
    ) -> Result<usize, ForthicError> {
        if let Some(deadline) = self.limits.deadline {
            if Instant::now() >= deadline {
                return Err(ForthicError::ExecutionLimitExceeded {
                    forthic: String::new(),
                    message: format!("Execution deadline exceeded before word '{word_name}'"),
                    location: None,
                    cause: None,
                });
            }
        }

        let next_step = self.steps + 1;
        if let Some(max_steps) = self.limits.max_steps {
            if next_step > max_steps {
                return Err(ForthicError::ExecutionLimitExceeded {
                    forthic: String::new(),
                    message: format!(
                        "Step limit exceeded ({max_steps}) before word '{word_name}'"
                    ),
                    location: None,
                    cause: None,
                });
            }
        }

        if capabilities.contains(&Capability::LlmAsk) {
            let next_llm = self.llm_calls + 1;
            if let Some(max_llm) = self.limits.max_llm_calls {
                if next_llm > max_llm {
                    return Err(ForthicError::ExecutionLimitExceeded {
                        forthic: String::new(),
                        message: format!(
                            "LLM call limit exceeded ({max_llm}) before word '{word_name}'"
                        ),
                        location: None,
                        cause: None,
                    });
                }
            }
            self.llm_calls = next_llm;
        }

        self.steps = next_step;
        Ok(next_step)
    }
}

// ========================================
// 6. PolicyHook & TraceSink
// ========================================

/// Result returned by [`PolicyHook::before_word`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    Allow,
    Deny(String),
    RequireApproval(String),
}

/// Runtime pre-word policy gate (human-in-the-loop approval or dynamic value checks).
pub trait PolicyHook: Send + Sync {
    fn before_word(&self, word: &dyn Word, ctx: &ExecContext) -> PolicyDecision;
}

/// Zero-overhead default policy hook that allows every word.
#[derive(Debug, Default, Clone, Copy)]
pub struct AllowAllPolicy;

impl PolicyHook for AllowAllPolicy {
    fn before_word(&self, _word: &dyn Word, _ctx: &ExecContext) -> PolicyDecision {
        PolicyDecision::Allow
    }
}

/// Single step record emitted to a [`TraceSink`] for Per-Run Receipts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceEvent {
    pub step: usize,
    pub word: String,
    pub capabilities: CapabilitySet,
    pub tags: BTreeSet<String>,
    pub dropped_state: Option<String>,
    pub dry_run: bool,
    /// Optional human-readable detail recorded by the word (e.g. planned write in `dry_run`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Observer sink for structured execution traces / Per-Run Receipts.
pub trait TraceSink: Send + Sync {
    fn record(&self, event: TraceEvent);
}

/// Zero-overhead default trace sink that discards events.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopTraceSink;

impl TraceSink for NoopTraceSink {
    fn record(&self, _event: TraceEvent) {}
}

/// In-memory thread-safe trace collector for receipts and tests.
#[derive(Debug, Default)]
pub struct VecTraceSink {
    events: Mutex<Vec<TraceEvent>>,
}

impl VecTraceSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn events(&self) -> Vec<TraceEvent> {
        self.events.lock().unwrap().clone()
    }

    pub fn clear(&self) {
        self.events.lock().unwrap().clear();
    }
}

impl TraceSink for VecTraceSink {
    fn record(&self, event: TraceEvent) {
        self.events.lock().unwrap().push(event);
    }
}
