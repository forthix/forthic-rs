//! Integration tests for Milestone 2.3 — Local SQLite FTS5 Crystallization Store (`src/crystallize.rs`).
//!
//! Proves:
//! 1. Saving and retrieving the Hero Workflow pipeline via natural-language intent query (0 LLM tokens on repeat).
//! 2. Hard vocabulary pre-filtering: pipelines requiring disallowed vocabularies (`github`, `net`)
//!    are NEVER returned when the caller only allows `git, fs`.
//! 3. Hit-count tracking (`save` upsert + `record_hit`) and deterministic `verified_caps` round-trip.

use forthic::crystallize::{CrystallizeError, CrystallizeStore};
use forthic::policy::{Capability, CapabilitySet};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const HERO_PIPELINE: &str = r#"# requires: git, github, fs, llm
14 DAYS AGO git.LOG                                    .commits STORE
"forthic/forthic-rs" "open" github.ISSUES              .issues  STORE
.commits LOAD .issues LOAD  "label" JOIN-BY            .joined  STORE
.joined LOAD "Draft release notes & highlight open risks" llm.ASK  "reports/release-brief.md" fs.WRITE"#;

fn vocabs(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn hero_caps() -> CapabilitySet {
    [
        Capability::FsRead(PathBuf::from(".")),
        Capability::FsWrite(PathBuf::from("reports/release-brief.md")),
        Capability::Net("api.github.com".to_string()),
        Capability::LlmAsk,
        Capability::ProcessExec("git".to_string()),
    ]
    .into_iter()
    .collect()
}

#[test]
fn test_save_and_lookup_hero_workflow_by_intent() {
    let store = CrystallizeStore::open_in_memory().unwrap();

    let id = store
        .save(
            "Draft release notes and highlight open GitHub risks from recent commits",
            &vocabs(&["git", "github", "fs", "llm"]),
            HERO_PIPELINE,
            &hero_caps(),
        )
        .unwrap();

    // Natural-language query with stemming & punctuation ("drafting", "&", "?")
    let matches = store
        .lookup(
            "drafting release notes & open risks?",
            &vocabs(&["git", "github", "fs", "llm"]),
            5,
        )
        .unwrap();

    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].id, id);
    assert_eq!(matches[0].forthic_pipeline, HERO_PIPELINE);
    assert_eq!(matches[0].hits, 1);
    assert_eq!(matches[0].verified_caps, hero_caps());
}

#[test]
fn test_hard_vocabulary_prefiltering_blocks_forbidden_pipelines() {
    let store = CrystallizeStore::open_in_memory().unwrap();

    // Pipeline A requires git, github, fs, llm (includes network-facing `github`)
    store
        .save(
            "Generate weekly release summary from git commits and GitHub issues",
            &vocabs(&["git", "github", "fs", "llm"]),
            HERO_PIPELINE,
            &hero_caps(),
        )
        .unwrap();

    // Pipeline B only requires local offline `git` + `fs`
    let local_pipeline = "# requires: git, fs\n14 DAYS AGO git.LOG TO-JSON \"reports/commits.json\" fs.WRITE";
    let local_caps: CapabilitySet = [
        Capability::FsRead(PathBuf::from(".")),
        Capability::FsWrite(PathBuf::from("reports/commits.json")),
        Capability::ProcessExec("git".to_string()),
    ]
    .into_iter()
    .collect();
    let local_id = store
        .save(
            "Generate weekly release summary from git commits",
            &vocabs(&["git", "fs"]),
            local_pipeline,
            &local_caps,
        )
        .unwrap();

    // Caller only allows `git` and `fs` — MUST NEVER receive Pipeline A (requires `github`, `llm`)!
    let offline_matches = store
        .lookup(
            "weekly release summary git commits github issues",
            &vocabs(&["git", "fs"]),
            10,
        )
        .unwrap();

    assert_eq!(offline_matches.len(), 1);
    assert_eq!(offline_matches[0].id, local_id);
    assert_eq!(offline_matches[0].forthic_pipeline, local_pipeline);
    assert!(offline_matches[0]
        .active_vocabularies
        .is_subset(&vocabs(&["git", "fs"])));

    // Caller allowing only `fs` gets 0 matches (neither pipeline is a subset)
    let fs_only = store
        .lookup("weekly release summary", &vocabs(&["fs"]), 10)
        .unwrap();
    assert!(fs_only.is_empty());
}

#[test]
fn test_hit_tracking_upsert_and_deterministic_caps_persistence() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let db_path = std::env::temp_dir().join(format!(
        "forthic-crystallize-{}-{nonce}.sqlite",
        std::process::id()
    ));

    let caps_a = hero_caps();
    // Insert same capabilities in reverse order to verify deterministic serialization
    let caps_b: CapabilitySet = [
        Capability::ProcessExec("git".to_string()),
        Capability::LlmAsk,
        Capability::Net("api.github.com".to_string()),
        Capability::FsWrite(PathBuf::from("reports/release-brief.md")),
        Capability::FsRead(PathBuf::from(".")),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        serde_json::to_string(&caps_a).unwrap(),
        serde_json::to_string(&caps_b).unwrap()
    );

    let id = {
        let store = CrystallizeStore::open(&db_path).unwrap();
        let id1 = store
            .save(
                "Release briefing",
                &vocabs(&["git", "github", "fs", "llm"]),
                HERO_PIPELINE,
                &caps_a,
            )
            .unwrap();
        // Saving the exact same entry again upserts and bumps hits to 2
        let id2 = store
            .save(
                "Release briefing",
                &vocabs(&["git", "github", "fs", "llm"]),
                HERO_PIPELINE,
                &caps_b,
            )
            .unwrap();
        assert_eq!(id1, id2);

        let hits = store.record_hit(id1).unwrap();
        assert_eq!(hits, 3);

        // Recording a hit for a nonexistent id returns NotFound
        let err = store.record_hit(999_999).unwrap_err();
        assert!(matches!(err, CrystallizeError::NotFound(999_999)));
        id1
    };

    // Re-open from disk and verify full persistence
    {
        let reopened = CrystallizeStore::open(&db_path).unwrap();
        let entry = reopened.get(id).unwrap().expect("entry must persist");
        assert_eq!(entry.hits, 3);
        assert_eq!(entry.verified_caps, caps_a);
        assert_eq!(entry.forthic_pipeline, HERO_PIPELINE);
    }

    let _ = fs::remove_file(&db_path);
}
