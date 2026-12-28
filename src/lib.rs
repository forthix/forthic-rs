//! Forthic - A stack-based, concatenative language for composable transformations
//!
//! Forthic is designed to enable powerful data transformations and orchestration
//! across multiple runtime environments.

// ForthicError is a large enum (variants carry source snippets and locations),
// so every Result<_, ForthicError> trips clippy::result_large_err. Boxing the
// error payload is a real refactor tracked in plans/TS-PARITY-BACKLOG.md;
// until then the size is an accepted trade-off.
#![allow(clippy::result_large_err)]

pub mod errors;
pub mod interpreter;
#[cfg(feature = "jsonrpc")]
pub mod jsonrpc;
pub mod literals;
pub mod module;
pub mod modules;
pub mod policy;
#[cfg(feature = "cli")]
pub mod repl;
pub mod sandbox;
pub mod telemetry;
pub mod tokenizer;
pub mod utils;
pub mod verify;
pub mod vocab;
pub mod word_options;
#[cfg(feature = "word-store")]
pub mod word_store;

// Re-export commonly used types
pub use errors::{CodeLocation, ForthicError};
pub use interpreter::{parse_requires, CompiledProgram, Interpreter, Stack};
pub use literals::{CompiledBlock, ForthicValue};
pub use module::{Module, PushBlockWord, Variable, Word};
pub use policy::{
    AllowAllPolicy, Capability, CapabilitySet, ExecContext, ExecLimits, LiftingMeta, NoopTraceSink,
    PolicyDecision, PolicyHook, StackEffect, StackType, TraceEvent, TraceSink, VecTraceSink,
    WordMetadata, WordProperties,
};
pub use sandbox::{enforce_capabilities, SandboxError, SandboxStatus};
pub use tokenizer::{Token, TokenType, Tokenizer};
pub use verify::{verify, Policy, VerifyReport, VerifyViolation};
pub use vocab::{format_llm_vocab, format_trait_badges, format_word_line, CORE_WORD_GROUPS};
pub use word_options::WordOptions;
#[cfg(feature = "word-store")]
pub use word_store::{SavedWordEntry, WordStore, WordStoreError};

// Re-export modules
pub use modules::standard::*;

/// Prelude module for convenient imports
pub mod prelude {
    pub use crate::errors::{CodeLocation, ForthicError};
    pub use crate::interpreter::{parse_requires, CompiledProgram, Interpreter, Stack};
    pub use crate::literals::{CompiledBlock, ForthicValue, LiteralHandler};
    pub use crate::module::{Module, PushBlockWord, Variable, Word};
    pub use crate::policy::{
        AllowAllPolicy, Capability, CapabilitySet, ExecContext, ExecLimits, LiftingMeta,
        NoopTraceSink, PolicyDecision, PolicyHook, StackEffect, StackType, TraceEvent, TraceSink,
        VecTraceSink, WordMetadata, WordProperties,
    };
    pub use crate::sandbox::{enforce_capabilities, SandboxError, SandboxStatus};
    pub use crate::tokenizer::{Token, TokenType, Tokenizer};
    pub use crate::utils;
    pub use crate::verify::{verify, Policy, VerifyReport, VerifyViolation};
    pub use crate::word_options::WordOptions;
    #[cfg(feature = "word-store")]
    pub use crate::word_store::{SavedWordEntry, WordStore, WordStoreError};
}
