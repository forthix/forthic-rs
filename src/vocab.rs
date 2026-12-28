//! Shared trait-badge and concise LLM vocabulary formatting (`forthix_vocab` & `forthix-eval`).
//!
//! Renders non-default word traits (`[lossy: ...]`, `[inverse: ...]`, `[cap: ...]`,
//! policy tags) and dense 1-line-per-word LLM prompts (`WORD (in -- out) | brief | [traits]`)
//! so `forthix mcp`, `forthix-eval --live`, and `docs/WORDS.md` stay strictly aligned.

use crate::interpreter::Interpreter;
use crate::module::Word;
use crate::policy::StackEffect;
use crate::verify::format_capability;
use std::collections::BTreeSet;

/// Canonical operation/intent-based grouping of all Forthic v1.0 core words.
///
/// Shared by `docs/WORDS.md` (`examples/generate_docs.rs`) and `forthix_vocab`
/// (`format_llm_vocab`) so documentation and LLM prompts use the exact same
/// 8 sections with zero duplicates.
pub const CORE_WORD_GROUPS: &[(&str, &[&str])] = &[
    (
        "Stack, Variables, Control & Errors",
        &[
            "DROP",
            "DUP",
            "SWAP",
            "STORE",
            "LOAD",
            "NULL",
            "DEFAULT",
            "IF",
            "WHEN",
            "TRY",
            "OK?",
            "ERROR?",
            "UNWRAP",
            "FAIL",
            "TYPE-OF",
            "EMPTY?",
            "INTERPOLATE",
            "PRINT",
            "~>",
        ],
    ),
    (
        "Lenses & Container Access (Arrays + Records)",
        &[
            "GET",
            "SET",
            "DEL",
            "KEYS",
            "VALUES",
            "PICK",
            "OMIT",
            "TO-ENTRIES",
            "FROM-ENTRIES",
            "COUNT",
            "CONTAINS?",
        ],
    ),
    (
        "Transform, Filter & Sequence",
        &[
            "MAP",
            "FILTER",
            "EACH",
            "REDUCE",
            "FIND",
            "SORT",
            "UNIQUE",
            "FIRST",
            "LAST",
            "NTH",
            "SLICE",
            "TAKE",
            "SKIP",
            "REVERSE",
            "APPEND",
            "ZIP",
            "FLATTEN",
            "RANGE",
            "DIFFERENCE",
            "INTERSECTION",
            "UNION",
        ],
    ),
    (
        "Deck 25 Shapes & Merging",
        &[
            "GROUP-BY", "INDEX-BY", "JOIN-BY", "MERGE-BY", "GLUE", "MERGE",
        ],
    ),
    (
        "Logic & Comparison",
        &[
            "==", "!=", "<", "<=", ">", ">=", "AND", "OR", "NOT", "ANY?", "ALL?", "TO-BOOL",
        ],
    ),
    (
        "Strings & JSON",
        &[
            "SPLIT",
            "JOIN",
            "REPLACE",
            "LOWERCASE",
            "UPPERCASE",
            "TRIM",
            "STARTS-WITH?",
            "ENDS-WITH?",
            "RE-MATCH?",
            "RE-MATCH",
            "TO-STRING",
            "TO-JSON",
            "FROM-JSON",
        ],
    ),
    (
        "Math & Numbers",
        &[
            "+", "-", "*", "/", "SUM", "MIN", "MAX", "ROUND", "ABS", "TO-INT", "TO-FLOAT",
        ],
    ),
    (
        "Date & Time",
        &[
            "TODAY",
            "NOW",
            "TO-DATE",
            "TO-DATETIME",
            "ADD-DAYS",
            "DAYS-BETWEEN",
            "DAYS",
            "HOURS",
            "MINUTES",
            "SECONDS",
            "AGO",
            "YEAR",
            "MONTH",
            "DAY-OF-WEEK",
        ],
    ),
];

/// Collect compact trait badges for `word` **only when non-default**.
///
/// Pure, lossless words without capabilities, inverses, or policy tags return
/// an empty `Vec` so docs and prompts stay uncluttered.
pub fn format_trait_badges(word: &dyn Word) -> Vec<String> {
    let mut badges = Vec::new();
    let props = word.properties();
    let caps = word.capabilities();

    if props.lossy {
        match &props.dropped_state {
            Some(dropped) if !dropped.is_empty() => badges.push(format!("lossy: {dropped}")),
            _ => badges.push("lossy".to_string()),
        }
    }
    if let Some(inv) = &props.inverse_word {
        if !inv.is_empty() {
            badges.push(format!("inverse: {inv}"));
        }
    }
    if !caps.is_empty() {
        let cap_list: Vec<String> = caps.iter().map(format_capability).collect();
        badges.push(format!("cap: {}", cap_list.join(", ")));
    }
    for tag in &props.tags {
        badges.push(tag.clone());
    }

    badges
}

fn format_stack_effect_inline(sig: &StackEffect) -> String {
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

/// Render a single word in dense 1-line LLM format:
/// `WORD (in -- out) | brief [| opts: ...] [| [traits]]`
pub fn format_word_line(word: &dyn Word) -> String {
    let sig = match word.doc() {
        Some(doc) => doc.stack_effect.to_string(),
        None => format_stack_effect_inline(&word.signature()),
    };

    let raw_desc = match word.doc() {
        Some(doc) => doc.description.to_string(),
        None => word.lifting().description,
    };

    let (brief, opts) = if let Some((b, o)) = raw_desc.split_once("Options:") {
        (
            b.trim().trim_end_matches('.'),
            Some(o.trim().trim_end_matches('.')),
        )
    } else {
        (raw_desc.trim().trim_end_matches('.'), None)
    };

    let mut line = format!("{} {} | {}", word.name(), sig, brief);
    if let Some(o) = opts {
        if !o.is_empty() {
            line.push_str(&format!(" | opts: {o}"));
        }
    }
    let badges = format_trait_badges(word);
    if !badges.is_empty() {
        line.push_str(&format!(" | [{}]", badges.join("; ")));
    }
    line
}

/// Render the concise, production LLM vocabulary prompt used by both
/// `forthix_vocab` (MCP) and `forthix-eval --live`.
pub fn format_llm_vocab(interp: &Interpreter, allowed_modules: &BTreeSet<String>) -> String {
    let app = interp.get_app_module();
    let mut host_lines: Vec<String> = Vec::new();
    let mut flow_pattern: Option<String> = None;

    for mod_name in allowed_modules {
        let prefix = format!("{mod_name}.");
        for word in app.words() {
            if word.name().starts_with(&prefix) {
                if flow_pattern.is_none() {
                    flow_pattern = word.lifting().flow_pattern.clone();
                }
                host_lines.push(format_word_line(word.as_ref()));
            }
        }
    }
    host_lines.sort();

    let mut out = String::from(
        "Forthic v1.0 (left-to-right concatenative dataflow). Return ONLY raw Forthic code.\n\
         Syntax: [ ... ] array | { .k v } record | ( ... ) static block | `val .x STORE` / `.x LOAD` | `{ .opt v } ~>` WordOptions\n\
         \n\
         Forthic Idioms (Not Python/JS):\n\
         - Variables: `.name` is a symbol, NOT a variable read — always use `val .name STORE` and `.name LOAD`.\n\
         - Strings: `+` is math-only; join strings with `[ \"a\" \"b\" ] \"\" JOIN` or `\"${dir}/file.txt\" INTERPOLATE` / `\"Hello ${name}\" INTERPOLATE` (only `${var}` from `.vars`, never expressions or `{...}`).\n\
         - Container-first: `GET`, `SET`, `DEL`, `CONTAINS?`, `PICK`, `OMIT` always take the container/haystack first.\n\
         - Conditionals: `IF` requires 3 args (`cond then else IF`); for 1-branch conditionals use `cond ( action ) WHEN`.\n\
         - Strict Deck 25 words: `GLUE` and `INDEX-BY` already fail loudly on key conflicts / duplicate IDs — no manual loops needed.\n\
         - Host writes: `\"content\" \"reports/out.md\" fs.WRITE` (content first, path second; `Landlock` enforces allowed paths).\n\
         \n\
         Core words by operation:\n",
    );
    for (group_name, words) in CORE_WORD_GROUPS {
        out.push_str(&format!("- {group_name}: {}\n", words.join(" ")));
    }

    if let Some(pattern) = flow_pattern {
        out.push_str("\nHero 4-line flow pattern:\n");
        out.push_str(pattern.trim());
        out.push('\n');
    }

    if !host_lines.is_empty() {
        out.push_str("\nActive host modules (require `# requires: ...` header):\n");
        for line in host_lines {
            out.push_str(&line);
            out.push('\n');
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::ModuleWord;
    use crate::policy::{Capability, CapabilitySet, WordProperties};

    fn noop(_: &mut dyn crate::module::InterpreterContext) -> Result<(), crate::ForthicError> {
        Ok(())
    }

    #[test]
    fn test_trait_badges_only_for_non_default() {
        let pure_word = ModuleWord::with_doc(
            "DUP".to_string(),
            noop,
            "( a -- a a )",
            "Duplicate top item",
        );
        assert!(format_trait_badges(&pure_word).is_empty());

        let lossy_word =
            ModuleWord::with_doc("JOIN-BY".to_string(), noop, "( l r k -- j )", "Pullback")
                .with_properties(
                    WordProperties::pure().with_lossy(true, Some("unmatched dropped")),
                );
        assert_eq!(
            format_trait_badges(&lossy_word),
            vec!["lossy: unmatched dropped".to_string()]
        );

        let print_word = ModuleWord::with_doc("PRINT".to_string(), noop, "( v -- )", "Print")
            .with_capabilities(CapabilitySet::singleton(Capability::Stdout));
        assert_eq!(
            format_trait_badges(&print_word),
            vec!["cap: stdout".to_string()]
        );
    }

    #[test]
    fn test_core_word_groups_cover_all_standard_words_without_duplicates() {
        use crate::modules::standard::{
            ArrayModule, BooleanModule, CoreModule, DateTimeModule, JSONModule, MathModule,
            RecordModule, StringModule,
        };

        let mut actual = BTreeSet::new();
        for module in [
            CoreModule::new().module().clone(),
            ArrayModule::new().module().clone(),
            BooleanModule::new().module().clone(),
            DateTimeModule::new().module().clone(),
            JSONModule::new().module().clone(),
            MathModule::new().module().clone(),
            RecordModule::new().module().clone(),
            StringModule::new().module().clone(),
        ] {
            for word in module.exportable_words() {
                actual.insert(word.name().to_string());
            }
        }

        let mut grouped = BTreeSet::new();
        for (group, names) in CORE_WORD_GROUPS {
            for name in *names {
                assert!(
                    grouped.insert((*name).to_string()),
                    "duplicate word '{name}' in CORE_WORD_GROUPS (group '{group}')"
                );
            }
        }

        let missing: Vec<_> = actual.difference(&grouped).cloned().collect();
        let extra: Vec<_> = grouped.difference(&actual).cloned().collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "CORE_WORD_GROUPS mismatch — missing: {missing:?}, extra: {extra:?}"
        );
        assert_eq!(CORE_WORD_GROUPS.len(), 8);
    }
}
