//! Shipped Journal Synthesis harness evaluation: drives the real
//! `plan_journal_map_chunks` -> `write_notes` -> `merge_notes` -> `write_brief`
//! map-reduce pipeline against the multi-week journal arcs in
//! `evals/journals/entries-v1.json`.

use crate::features::conversation::synthesis::{
    group_for_merge, merge_notes, notes, plan_journal_map_chunks, synthesis_part_chars,
    write_brief, write_notes, JournalSynthesisEntry, Note, SynthesisEntryKind,
};
use async_trait::async_trait;
use lattice_core::application::ports::llm_port::{
    CompletionInput, CompletionRequest, CompletionResponse,
};
use lattice_core::application::ports::LLMPort;
use lattice_core::shared::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;

#[derive(Debug, Deserialize)]
struct JournalsDataset {
    arcs: Vec<JournalArc>,
    cases: Vec<JournalCase>,
}

#[derive(Debug, Deserialize)]
struct JournalArc {
    id: String,
    entries: Vec<JournalArcEntry>,
}

#[derive(Debug, Deserialize)]
struct JournalArcEntry {
    id: String,
    date: String,
    title: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct JournalCase {
    id: String,
    arc_id: String,
    category: String,
}

#[derive(Debug, Serialize)]
struct JournalEvalRow {
    case_id: String,
    arc_id: String,
    output: String,
    chunks: usize,
    mapped_notes: usize,
    elapsed_ms: u128,
}

fn dataset_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../evals/journals/entries-v1.json")
}

fn arc_to_entries(arc: &JournalArc) -> Vec<JournalSynthesisEntry> {
    arc.entries
        .iter()
        .map(|entry| JournalSynthesisEntry {
            conversation_id: String::new(),
            title: format!("{} — {}", entry.date, entry.title),
            updated_at: entry.date.clone(),
            message_count: 1,
            transcript: format!("NOTE ({}): {}", entry.date, entry.content),
            kind: SynthesisEntryKind::Note,
            source_id: entry.id.clone(),
            sources: Vec::new(),
            messages: Vec::new(),
        })
        .collect()
}

/// Runs Lattice's real shipped journal synthesis pipeline (`plan_journal_map_chunks`,
/// `write_notes`, `group_for_merge`/`merge_notes`, `write_brief`) over one multi-week arc.
async fn synthesize_arc(llm: &dyn LLMPort, arc: &JournalArc) -> Result<(String, usize, usize)> {
    synthesize_arc_with_part_chars(llm, arc, synthesis_part_chars(llm)).await
}

async fn synthesize_arc_with_part_chars(
    llm: &dyn LLMPort,
    arc: &JournalArc,
    part_chars: usize,
) -> Result<(String, usize, usize)> {
    let entries = arc_to_entries(arc);
    let titles: Vec<String> = entries.iter().map(|e| e.title.clone()).collect();
    let chunks = plan_journal_map_chunks(&entries, part_chars)?;
    let total_chunks = chunks.len();

    let mut mapped: Vec<Vec<Note>> = Vec::with_capacity(total_chunks);
    for (index, chunk) in chunks.iter().enumerate() {
        let notes = write_notes(llm, chunk, index, total_chunks).await?;
        mapped.push(notes);
    }
    let mapped_notes = mapped.iter().map(Vec::len).sum();

    let mut current = mapped;
    while current.len() > 1 {
        let groups = group_for_merge(&current, &titles, part_chars)?;
        if groups.len() == 1 && groups[0].len() == current.len() {
            break;
        }
        let total_groups = groups.len();
        let mut next = Vec::with_capacity(total_groups);
        for (idx, group) in groups.into_iter().enumerate() {
            let merged = merge_notes(llm, &group, &titles, idx + 1, total_groups).await?;
            next.push(merged);
        }
        current = next;
    }

    let brief = write_brief(llm, &current, &titles).await?;
    Ok((brief, total_chunks, mapped_notes))
}

struct ScriptedSynthesisModel {
    merge_calls: std::sync::atomic::AtomicUsize,
}

impl ScriptedSynthesisModel {
    fn new() -> Self {
        Self {
            merge_calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn merge_calls(&self) -> usize {
        self.merge_calls.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait]
impl lattice_core::application::ports::CompletionPort for ScriptedSynthesisModel {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        let prompt_text: String = request
            .input()
            .iter()
            .filter_map(|item| match item {
                CompletionInput::Message { content, .. } => Some(content.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");

        if prompt_text.contains("final journal brief") {
            return Ok(CompletionResponse::from_text(
                json!({
                    "brief": "## Executive Summary\nSynthesized brief from chunk notes [n1].\n\n## Detailed Synthesis\n### Progress\nDetails captured.\n\n## Action Plan\n1. Follow up.\n\n## Decisions and Assumptions\n- Recorded.\n\n## Open Questions and Risks\n- None identified.\n\n## Evidence Map\n| Claim | Supporting entries | Confidence |\n|---|---|---|\n| Progress | Entry 1 | High |"
                })
                .to_string(),
            ));
        }

        if prompt_text.contains("Merge these chunk syntheses") {
            self.merge_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let handles: Vec<String> = prompt_text
                .lines()
                .filter_map(|line| {
                    let rest = line.trim().strip_prefix("- [")?;
                    let handle = rest.split(']').next()?;
                    handle.starts_with('n').then(|| handle.to_string())
                })
                .collect();
            return Ok(CompletionResponse::from_text(
                json!({
                    "highlights": [{"text": format!("Merged {} notes", handles.len()), "from": handles}],
                    "practical_details": [],
                    "decisions_constraints": [],
                    "open_questions_risks": [],
                    "evidence_notes": []
                })
                .to_string(),
            ));
        }

        // Map step: emit one entry object per shown `[eN]` handle.
        let mut entries = Vec::new();
        for line in prompt_text.lines() {
            if let Some(rest) = line.strip_prefix("ENTRY [") {
                if let Some(handle) = rest.split(']').next() {
                    entries.push(json!({
                        "of": handle,
                        "highlights": [{"text": format!("Captured {handle}"), "sources": []}],
                        "practical_details": [],
                        "decisions_constraints": [],
                        "open_questions_risks": [],
                        "evidence_notes": []
                    }));
                }
            }
        }
        Ok(CompletionResponse::from_text(
            json!({ "entries": entries }).to_string(),
        ))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for ScriptedSynthesisModel {
    fn model_name(&self) -> &str {
        "scripted-synthesis"
    }

    fn max_context_tokens(&self) -> usize {
        32_768
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for ScriptedSynthesisModel {}

impl lattice_core::application::ports::BackendTelemetry for ScriptedSynthesisModel {}

impl lattice_core::application::ports::PromptCacheControl for ScriptedSynthesisModel {}

#[tokio::test]
async fn journals_production_synthesis_runs_all_three_arcs_through_map_and_brief() -> Result<()> {
    let dataset: JournalsDataset = serde_json::from_str(&std::fs::read_to_string(dataset_path())?)?;
    assert_eq!(dataset.arcs.len(), 3);
    let model = ScriptedSynthesisModel::new();

    for arc in &dataset.arcs {
        let (brief, chunks, notes) = synthesize_arc(&model, arc).await?;
        assert!(chunks >= 1, "{}: expected >= 1 chunk", arc.id);
        assert_eq!(
            notes,
            arc.entries.len(),
            "{}: expected every entry mapped",
            arc.id
        );
        assert!(brief.contains("## Executive Summary"), "{brief}");
        assert!(brief.contains("## Evidence Map"), "{brief}");
    }
    Ok(())
}

#[tokio::test]
async fn journals_production_synthesis_exercises_multi_chunk_map_merge_and_brief() -> Result<()> {
    let dataset: JournalsDataset = serde_json::from_str(&std::fs::read_to_string(dataset_path())?)?;
    let arc = dataset.arcs.first().expect("at least one arc");
    let model = ScriptedSynthesisModel::new();
    // Constrain per-call budget just above prompt overhead so the multi-week arc
    // splits into multiple map chunks and triggers at least one merge_notes pass.
    let tight_budget = notes::map_overhead()?.max(notes::synthesis_overhead()?) + 900;
    let (brief, chunks, notes) = synthesize_arc_with_part_chars(&model, arc, tight_budget).await?;
    assert!(
        chunks >= 2,
        "{}: expected >= 2 chunks, got {chunks}",
        arc.id
    );
    assert!(
        model.merge_calls() >= 1,
        "{}: expected merge_notes loop to execute at least once",
        arc.id
    );
    assert!(notes >= arc.entries.len());
    assert!(brief.contains("## Executive Summary"), "{brief}");
    assert!(brief.contains("## Evidence Map"), "{brief}");
    Ok(())
}

#[tokio::test]
#[ignore = "requires LATTICE_LLAMACPP_SETTINGS and LATTICE_JOURNALS_EVAL_OUT; makes real model requests"]
async fn live_journals_synthesis_eval() -> Result<()> {
    let out_path = std::env::var("LATTICE_JOURNALS_EVAL_OUT").map_err(|_| {
        AppError::InvalidConfig(
            "Set LATTICE_JOURNALS_EVAL_OUT to the JSONL output file path.".into(),
        )
    })?;
    let dataset: JournalsDataset = serde_json::from_str(&std::fs::read_to_string(dataset_path())?)?;
    let llm = crate::tests::live_llama_cpp::live_model().await?;

    let weekly_cases: Vec<&JournalCase> = dataset
        .cases
        .iter()
        .filter(|c| c.category == "weekly_brief")
        .collect();
    let mut lines = Vec::with_capacity(weekly_cases.len());

    for (idx, case) in weekly_cases.iter().enumerate() {
        let arc = dataset
            .arcs
            .iter()
            .find(|a| a.id == case.arc_id)
            .expect("matching arc");
        let started = std::time::Instant::now();
        let (brief, chunks, mapped_notes) = synthesize_arc(llm.as_ref(), arc).await?;
        let elapsed_ms = started.elapsed().as_millis();
        println!(
            "[{}/{}] {} ({}) chunks={} notes={} {}ms",
            idx + 1,
            weekly_cases.len(),
            case.id,
            case.arc_id,
            chunks,
            mapped_notes,
            elapsed_ms
        );
        let row = JournalEvalRow {
            case_id: case.id.clone(),
            arc_id: case.arc_id.clone(),
            output: brief,
            chunks,
            mapped_notes,
            elapsed_ms,
        };
        lines.push(serde_json::to_string(&row)?);
    }

    std::fs::write(&out_path, format!("{}\n", lines.join("\n")))?;
    Ok(())
}
