//! Algebra → Kernel Linux Landlock sandbox bridge for Forthic v1.0.
//!
//! Translates a verified [`CapabilitySet`] into kernel-enforced Linux Landlock
//! filesystem rules (`ABI::V5`) on the calling thread/process before word 1 executes:
//! - [`Capability::FsRead`] → `AccessFs::from_read(ABI::V5)` (dirs) / `AccessFs::ReadFile` (files)
//! - [`Capability::FsWrite`] → `AccessFs::from_write(ABI::V5)` (ensuring target/parent dir exists)
//!
//! On non-Linux targets, or when built without the `sandbox` feature,
//! [`enforce_capabilities`] returns `Ok(SandboxStatus::Unsupported)`.

use crate::policy::CapabilitySet;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

/// Enforcement status returned by [`enforce_capabilities`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SandboxStatus {
    /// Full Landlock kernel enforcement active on the current thread/process.
    FullyEnforced,
    /// Partial Landlock kernel enforcement (older kernel ABI).
    PartiallyEnforced,
    /// Kernel did not enforce Landlock rules.
    NotEnforced,
    /// Non-Linux target or compiled without `--features sandbox`.
    Unsupported,
}

/// Error returned when preparing or applying Landlock sandbox rules fails.
#[derive(Debug, Error)]
pub enum SandboxError {
    #[error("sandbox filesystem error for '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("sandbox ruleset error: {0}")]
    Ruleset(String),
}

/// Enforce the filesystem capabilities in `caps` on the current thread/process
/// using Linux Landlock (`ABI::V5`).
///
/// Once applied, the kernel permanently confines the calling thread (and any
/// child threads/processes it spawns) to the allowlisted read/write paths;
/// any filesystem access outside `caps` fails with `EACCES` (`PermissionDenied`).
#[cfg(all(target_os = "linux", feature = "sandbox"))]
pub fn enforce_capabilities(caps: &CapabilitySet) -> Result<SandboxStatus, SandboxError> {
    use crate::policy::Capability;
    use landlock::{
        Access, AccessFs, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr,
        RulesetStatus, ABI,
    };
    use std::fs;
    use std::path::Path;

    let abi = ABI::V5;
    let mut ruleset = Ruleset::default()
        .handle_access(AccessFs::from_all(abi))
        .map_err(|e| SandboxError::Ruleset(e.to_string()))?
        .create()
        .map_err(|e| SandboxError::Ruleset(e.to_string()))?;

    for cap in caps.iter() {
        match cap {
            Capability::FsRead(raw_path) => {
                let target = if raw_path == Path::new("*") {
                    PathBuf::from("/")
                } else {
                    raw_path.clone()
                };

                let access = if target.is_file() {
                    AccessFs::ReadFile.into()
                } else {
                    AccessFs::from_read(abi)
                };

                let fd = PathFd::new(&target).map_err(|e| {
                    SandboxError::Ruleset(format!("FsRead '{}': {e}", target.display()))
                })?;
                ruleset = ruleset
                    .add_rule(PathBeneath::new(fd, access))
                    .map_err(|e| SandboxError::Ruleset(e.to_string()))?;
            }
            Capability::FsWrite(raw_path) => {
                let dir_target = resolve_write_directory(raw_path)?;
                if !dir_target.exists() {
                    fs::create_dir_all(&dir_target).map_err(|source| SandboxError::Io {
                        path: dir_target.clone(),
                        source,
                    })?;
                }

                let fd = PathFd::new(&dir_target).map_err(|e| {
                    SandboxError::Ruleset(format!("FsWrite '{}': {e}", dir_target.display()))
                })?;
                // Mask out file/dir removal so FsWrite never grants kernel deletion;
                // only explicit Capability::FsDelete grants RemoveFile | RemoveDir.
                let write_access =
                    AccessFs::from_write(abi) & !(AccessFs::RemoveFile | AccessFs::RemoveDir);
                ruleset = ruleset
                    .add_rule(PathBeneath::new(fd, write_access))
                    .map_err(|e| SandboxError::Ruleset(e.to_string()))?;
            }
            Capability::FsDelete(raw_path) => {
                let dir_target = resolve_write_directory(raw_path)?;
                if dir_target.exists() {
                    let fd = PathFd::new(&dir_target).map_err(|e| {
                        SandboxError::Ruleset(format!("FsDelete '{}': {e}", dir_target.display()))
                    })?;
                    let del_access = AccessFs::RemoveFile | AccessFs::RemoveDir | AccessFs::ReadDir;
                    ruleset = ruleset
                        .add_rule(PathBeneath::new(fd, del_access))
                        .map_err(|e| SandboxError::Ruleset(e.to_string()))?;
                }
            }
            Capability::ProcessExec(_) => {
                // Allow read+exec of standard OS binary/library paths so an allowlisted
                // subprocess (e.g. `git`) can load shared libraries without exposing user
                // home directories, secrets, or write permissions.
                for sys_path in [
                    "/usr",
                    "/bin",
                    "/lib",
                    "/lib64",
                    "/etc/ld.so.cache",
                    "/etc/ld.so.conf",
                    "/etc/ld.so.conf.d",
                    "/etc/gitconfig",
                ] {
                    let p = Path::new(sys_path);
                    if !p.exists() {
                        continue;
                    }
                    let access = if p.is_file() {
                        AccessFs::ReadFile.into()
                    } else {
                        AccessFs::from_read(abi)
                    };
                    if let Ok(fd) = PathFd::new(p) {
                        ruleset = ruleset
                            .add_rule(PathBeneath::new(fd, access))
                            .map_err(|e| SandboxError::Ruleset(e.to_string()))?;
                    }
                }
                // Subprocess spawning (`Stdio::null()`) opens `/dev/null`.
                if let Ok(fd) = PathFd::new("/dev/null") {
                    let dev_null_access = AccessFs::ReadFile | AccessFs::WriteFile;
                    ruleset = ruleset
                        .add_rule(PathBeneath::new(fd, dev_null_access))
                        .map_err(|e| SandboxError::Ruleset(e.to_string()))?;
                }
            }
            Capability::Net(_) => {
                // Allow read-only DNS & system CA bundle paths when network access is granted.
                for net_path in [
                    "/etc/resolv.conf",
                    "/etc/hosts",
                    "/etc/nsswitch.conf",
                    "/etc/ssl",
                    "/etc/pki",
                ] {
                    let p = Path::new(net_path);
                    if !p.exists() {
                        continue;
                    }
                    let access = if p.is_file() {
                        AccessFs::ReadFile.into()
                    } else {
                        AccessFs::from_read(abi)
                    };
                    if let Ok(fd) = PathFd::new(p) {
                        ruleset = ruleset
                            .add_rule(PathBeneath::new(fd, access))
                            .map_err(|e| SandboxError::Ruleset(e.to_string()))?;
                    }
                }
                // Subprocess spawning (`Stdio::null()`) opens `/dev/null`.
                if let Ok(fd) = PathFd::new("/dev/null") {
                    let dev_null_access = AccessFs::ReadFile | AccessFs::WriteFile;
                    ruleset = ruleset
                        .add_rule(PathBeneath::new(fd, dev_null_access))
                        .map_err(|e| SandboxError::Ruleset(e.to_string()))?;
                }
            }
            // Other non-filesystem capabilities are governed by static verification
            // and runtime hooks.
            Capability::LlmAsk | Capability::Stdout | Capability::Meta | Capability::Custom(_) => {}
        }
    }

    let status = ruleset
        .restrict_self()
        .map_err(|e| SandboxError::Ruleset(e.to_string()))?;

    Ok(match status.ruleset {
        RulesetStatus::FullyEnforced => SandboxStatus::FullyEnforced,
        RulesetStatus::PartiallyEnforced => SandboxStatus::PartiallyEnforced,
        RulesetStatus::NotEnforced => SandboxStatus::NotEnforced,
    })
}

/// Resolve an `FsWrite` capability path to the directory that must be granted
/// `AccessFs::from_write` prior to `restrict_self()`.
///
/// - `"*"` → `"/"`
/// - Existing directory or trailing-slash path (e.g. `"reports/"`) → that directory
/// - File path (e.g. `"reports/release-brief.md"`) → its parent directory (`"reports"`, or `"."` if bare)
#[cfg(all(target_os = "linux", feature = "sandbox"))]
fn resolve_write_directory(path: &std::path::Path) -> Result<PathBuf, SandboxError> {
    if path == std::path::Path::new("*") {
        return Ok(PathBuf::from("/"));
    }
    if path.is_dir() || path.to_string_lossy().ends_with('/') {
        return Ok(path.to_path_buf());
    }
    if !path.exists() && path.extension().is_none() {
        // Non-existent path without an extension (e.g. `reports`) treated as a directory.
        return Ok(path.to_path_buf());
    }
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    Ok(parent)
}

/// Fallback on non-Linux targets or builds without `--features sandbox`.
#[cfg(not(all(target_os = "linux", feature = "sandbox")))]
pub fn enforce_capabilities(_caps: &CapabilitySet) -> Result<SandboxStatus, SandboxError> {
    Ok(SandboxStatus::Unsupported)
}
