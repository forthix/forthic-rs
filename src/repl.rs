//! Policy-masked Tab completion and inline ghost hints (`rustyline::Helper`)
//! for the interactive `forthix` REPL.
//!
//! Only exposes words in $V^{-1}(P)$ (allowed by the active [`Policy`]) plus
//! session-defined / saved words and outer-host `/slash` meta-commands.

use crate::interpreter::Interpreter;
use crate::literals::ForthicValue;
use crate::module::Word;
use crate::policy::{Capability, StackEffect, StackType};
use crate::verify::{format_capability, Policy};
use crate::vocab::format_trait_badges;
use rustyline::completion::{Completer, Pair};
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::validate::Validator;
use rustyline::{Context, Helper};
use std::borrow::Cow;
use std::collections::BTreeMap;

/// Outer-host `/slash` meta-commands available in the interactive REPL.
pub const SLASH_COMMANDS: &[(&str, &str)] = &[
    ("/0", "Zoom into top stack item (same as /show 0)"),
    ("/1", "Zoom into stack item 1"),
    ("/show", "Zoom into stack item <n> (/show 0)"),
    ("/stack", "Show all stack items with indices"),
    ("/vocab", "Print policy-masked vocabulary V⁻¹(P)"),
    ("/doc", "Show full signature, options, caps & examples for <WORD>"),
    ("/save", "Verify & save composed lines as <NAME> [intent...]"),
    ("/undo", "Restore previous turn's stack and drop last line"),
    ("/clear", "Clear stack and recorded pipeline lines"),
    ("/help", "Show REPL commands and tips"),
    ("/quit", "Exit the REPL"),
];

/// Metadata for a single policy-allowed word in the REPL helper.
#[derive(Debug, Clone)]
pub struct ReplWordInfo {
    pub name: String,
    pub signature: String,
    pub description: String,
    pub opts: Option<String>,
    pub capabilities: Vec<String>,
    pub badges: Vec<String>,
    pub examples: Vec<String>,
}

/// Map a live [`ForthicValue`] on the persistent REPL stack to its static [`StackType`]
/// so `verify_with_initial_stack` checks multi-turn pipelines accurately.
pub fn value_to_stack_type(val: &ForthicValue) -> StackType {
    match val {
        ForthicValue::Null => StackType::Any,
        ForthicValue::Bool(_) => StackType::Bool,
        ForthicValue::Int(_) => StackType::Int,
        ForthicValue::Float(_) => StackType::Float,
        ForthicValue::String(_) | ForthicValue::DotSymbol(_) => StackType::Str,
        ForthicValue::Array(_) => StackType::List,
        ForthicValue::Record(_) => StackType::Record,
        ForthicValue::Date(_) => StackType::Date,
        ForthicValue::Time(_) => StackType::Time,
        ForthicValue::DateTime(_) => StackType::DateTime,
        ForthicValue::Duration(_) => StackType::Duration,
        ForthicValue::Block(_) => StackType::Block,
        ForthicValue::WordOptions(_)
        | ForthicValue::StartArrayMarker
        | ForthicValue::StartRecordMarker => StackType::Any,
    }
}

fn format_sig_inline(sig: &StackEffect) -> String {
    let ins = if sig.variadic_input {
        "...".to_string()
    } else {
        sig.inputs
            .iter()
            .map(|t| format!("{t:?}").to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let outs = sig
        .outputs
        .iter()
        .map(|t| format!("{t:?}").to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    match (ins.is_empty(), outs.is_empty()) {
        (true, true) => "( -- )".to_string(),
        (true, false) => format!("( -- {outs} )"),
        (false, true) => format!("( {ins} -- )"),
        (false, false) => format!("( {ins} -- {outs} )"),
    }
}

fn word_to_info(word: &dyn Word) -> ReplWordInfo {
    let signature = match word.doc() {
        Some(doc) => doc.stack_effect.to_string(),
        None => format_sig_inline(&word.signature()),
    };
    let raw_desc = match word.doc() {
        Some(doc) => doc.description.to_string(),
        None => word.lifting().description,
    };
    let (brief, opts) = if let Some((b, o)) = raw_desc.split_once("Options:") {
        (
            b.trim().trim_end_matches('.').to_string(),
            Some(o.trim().trim_end_matches('.').to_string()),
        )
    } else {
        (raw_desc.trim().trim_end_matches('.').to_string(), None)
    };
    let capabilities: Vec<String> = word
        .capabilities()
        .iter()
        .map(format_capability)
        .collect();
    let badges = format_trait_badges(word);
    let examples = word.lifting().examples;

    ReplWordInfo {
        name: word.name().to_string(),
        signature,
        description: brief,
        opts,
        capabilities,
        badges,
        examples,
    }
}

/// Policy-masked `rustyline` helper providing Tab completion and inline ghost hints.
#[derive(Debug, Clone)]
pub struct ReplHelper {
    words: BTreeMap<String, ReplWordInfo>,
    color_hints: bool,
}

impl ReplHelper {
    /// Build a policy-masked helper containing ONLY $V^{-1}(P)$ words.
    pub fn from_policy(interp: &Interpreter, policy: &Policy, color_hints: bool) -> Self {
        let mut words = BTreeMap::new();
        let app = interp.get_app_module();

        // 1. Host words in `policy.modules` whose capabilities are all permitted
        for mod_name in &policy.modules {
            let prefix = format!("{mod_name}.");
            for word in app.words() {
                if !word.name().starts_with(&prefix) {
                    continue;
                }
                let allowed = word
                    .capabilities()
                    .iter()
                    .all(|cap| policy.allows_capability(cap));
                if allowed {
                    let info = word_to_info(word.as_ref());
                    words.insert(info.name.clone(), info);
                }
            }
        }

        // 2. Standard core words (mask `PRINT` if `Capability::Stdout` is not allowed)
        let allow_stdout = policy.allows_capability(&Capability::Stdout);
        for word in app.words() {
            let name = word.name();
            if name.contains('.') || name.starts_with('<') {
                continue;
            }
            if name == "PRINT" && !allow_stdout {
                continue;
            }
            let allowed = word
                .capabilities()
                .iter()
                .all(|cap| policy.allows_capability(cap));
            if allowed {
                let info = word_to_info(word.as_ref());
                words.entry(info.name.clone()).or_insert(info);
            }
        }

        Self { words, color_hints }
    }

    /// Register a newly saved or session-defined word in the live completer & hinter.
    pub fn add_custom_word(
        &mut self,
        name: impl Into<String>,
        signature: impl Into<String>,
        description: impl Into<String>,
        capabilities: Vec<String>,
    ) {
        let name = name.into();
        self.words.insert(
            name.clone(),
            ReplWordInfo {
                name,
                signature: signature.into(),
                description: description.into(),
                opts: None,
                capabilities,
                badges: Vec::new(),
                examples: Vec::new(),
            },
        );
    }

    /// Look up word documentation (returns `None` if word is unknown or disallowed by policy).
    pub fn get_word(&self, name: &str) -> Option<&ReplWordInfo> {
        self.words.get(name).or_else(|| {
            let upper = name.to_ascii_uppercase();
            self.words.get(&upper)
        })
    }

    /// Return all policy-masked completion candidates for `prefix`.
    pub fn complete_token(&self, prefix: &str) -> Vec<String> {
        if prefix.starts_with('/') {
            return SLASH_COMMANDS
                .iter()
                .map(|(cmd, _)| (*cmd).to_string())
                .filter(|cmd| cmd.starts_with(prefix))
                .collect();
        }
        if prefix.is_empty() {
            return self.words.keys().cloned().collect();
        }
        let lower = prefix.to_ascii_lowercase();
        let mut exact_case: Vec<String> = Vec::new();
        let mut ci_matches: Vec<String> = Vec::new();
        for name in self.words.keys() {
            if name.starts_with(prefix) {
                exact_case.push(name.clone());
            } else if name.to_ascii_lowercase().starts_with(&lower) {
                ci_matches.push(name.clone());
            }
        }
        exact_case.extend(ci_matches);
        exact_case
    }

    /// Compute the inline ghost hint for the current input line (stack effect + key options).
    pub fn hint_for_line(&self, line: &str) -> Option<String> {
        if line.is_empty() || line.ends_with(char::is_whitespace) {
            return None;
        }
        let token = line.rsplit(char::is_whitespace).next()?;
        if token.is_empty() {
            return None;
        }
        if token.starts_with('/') {
            let matches: Vec<(&str, &str)> = SLASH_COMMANDS
                .iter()
                .copied()
                .filter(|(cmd, _)| cmd.starts_with(token))
                .collect();
            if matches.len() == 1 {
                let (cmd, desc) = matches[0];
                let rest = &cmd[token.len()..];
                return Some(format!("{rest}  {desc}"));
            }
            return None;
        }

        // Exact match first
        if let Some(info) = self.words.get(token) {
            return Some(format_inline_hint(info, ""));
        }

        // Unique prefix match (len >= 2)
        if token.len() >= 2 {
            let matches = self.complete_token(token);
            if matches.len() == 1 {
                if let Some(info) = self.words.get(&matches[0]) {
                    let completion_rest = if matches[0].starts_with(token) {
                        &matches[0][token.len()..]
                    } else {
                        ""
                    };
                    return Some(format_inline_hint(info, completion_rest));
                }
            }
        }
        None
    }
}

fn format_inline_hint(info: &ReplWordInfo, suffix: &str) -> String {
    let mut hint = format!("{suffix} {}", info.signature);
    if let Some(ref opts) = info.opts {
        let short_opts = if opts.chars().count() > 56 {
            let mut s: String = opts.chars().take(55).collect();
            s.push('…');
            s
        } else {
            opts.clone()
        };
        hint.push_str(&format!("  opts: {short_opts}"));
    }
    hint
}

impl Helper for ReplHelper {}
impl Validator for ReplHelper {}

impl Completer for ReplHelper {
    type Candidate = Pair;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        _ctx: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        let slice = &line[..pos];
        let start = slice
            .rfind(char::is_whitespace)
            .map(|i| i + 1)
            .unwrap_or(0);
        let token = &slice[start..];
        let candidates = self
            .complete_token(token)
            .into_iter()
            .map(|name| Pair {
                display: name.clone(),
                replacement: name,
            })
            .collect();
        Ok((start, candidates))
    }
}

impl Hinter for ReplHelper {
    type Hint = String;

    fn hint(&self, line: &str, pos: usize, _ctx: &Context<'_>) -> Option<String> {
        if pos < line.len() {
            return None;
        }
        self.hint_for_line(line)
    }
}

impl Highlighter for ReplHelper {
    fn highlight_hint<'h>(&self, hint: &'h str) -> Cow<'h, str> {
        if self.color_hints {
            Cow::Owned(format!("\x1b[2;37m{hint}\x1b[0m"))
        } else {
            Cow::Borrowed(hint)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::host::{fs_module, FsHostConfig};
    use std::path::PathBuf;

    #[test]
    fn test_repl_helper_masks_disallowed_words_and_completes_slash() {
        let policy = Policy::new()
            .with_module("fs")
            .with_capability(Capability::FsRead(PathBuf::from(".")));
        let mut interp = Interpreter::standard("UTC");
        interp
            .register_host_module(fs_module(FsHostConfig::new(".")), "fs")
            .unwrap();

        let helper = ReplHelper::from_policy(&interp, &policy, false);

        // Policy-allowed `fs.` words appear; `fs.WRITE` / `fs.PATCH` / `fs.RM` are masked out
        let fs_completions = helper.complete_token("fs.");
        assert!(fs_completions.contains(&"fs.RECENT".to_string()));
        assert!(fs_completions.contains(&"fs.LS".to_string()));
        assert!(fs_completions.contains(&"fs.GREP".to_string()));
        assert!(!fs_completions.contains(&"fs.WRITE".to_string()));
        assert!(!fs_completions.contains(&"fs.PATCH".to_string()));
        assert!(!fs_completions.contains(&"fs.RM".to_string()));

        // Slash meta-command completion
        let slash = helper.complete_token("/s");
        assert!(slash.contains(&"/save".to_string()));
        assert!(slash.contains(&"/stack".to_string()));
        assert!(slash.contains(&"/show".to_string()));

        // Inline ghost hint shows stack effect + options
        let hint = helper.hint_for_line("fs.GREP").expect("hint for fs.GREP");
        assert!(hint.contains("( str -- list )"));
        assert!(hint.contains("opts:"));

        // Unique prefix hint
        let prefix_hint = helper
            .hint_for_line("fs.REC")
            .expect("unique prefix hint for fs.REC");
        assert!(prefix_hint.starts_with("ENT "));
        assert!(prefix_hint.contains("( -- list )"));
    }
}
