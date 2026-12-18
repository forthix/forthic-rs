//! Immutable Hero Workflow host capability modules for Forthic v1.0.
//!
//! All host modules are registered with mandatory non-empty prefixes via
//! [`crate::Interpreter::register_host_module`], execute synchronously, carry
//! full 4-field `Word` metadata (`signature`, `capabilities`, `properties`,
//! `lifting`), and respect `ExecContext::dry_run`.

pub mod fs;
pub mod git;
pub mod github;
pub mod llm;

pub use fs::{fs_module, FsHostConfig};
pub use git::{git_module, GitHostConfig};
pub use github::{github_module, GithubHostConfig, GITHUB_FIXTURE_ENV};
pub use llm::{
    llm_module, DeterministicMockBackend, LlmBackend, LlmHostConfig, OpenAiCompatibleBackend,
};
