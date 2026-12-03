//! The input of a section repair, and the corrections taken from its answer.

use super::*;

/// `failure` without what the entry and the sentence labels say instead.
fn row_of(failure: &Value) -> Value {
    let mut row = failure.clone();
    if let Some(fields) = row.as_object_mut() {
        for key in ["unit", "claimId", "sentence", "evidence"] {
            fields.shift_remove(key);
        }
    }
    row
}

/// The entry for the failed claims `ids` of section `unit`.
fn failed_in(
    ledger: &ClaimLedger,
    unit: usize,
    ids: Vec<String>,
    claims: Vec<Claim>,
    execution: Option<Told<Value>>,
) -> Failed {
    let named: Vec<ClaimId> = ids.iter().cloned().map(ClaimId).collect();
    let sent = ledger.with_cotenants(&named);
    let of_unit = |set: Vec<Protected>| -> Vec<Protected> {
        set.into_iter().filter(|held| held.unit == unit).collect()
    };
    Failed {
        id: ids.first().cloned().unwrap_or_default(),
        claims,
        targets: Internal::of(of_unit(Protected::of_claims(ledger, &sent))),
        protected: Internal::of(of_unit(Protected::of_ledger(ledger, &sent))),
        ids: Internal::of(ids),
        shown: Internal::of(None),
        execution,
    }
}

/// What a section's repair is asked, from the work that remains for it.
pub(super) fn section_input(
    llm: &dyn LLMPort,
    ledger: &ClaimLedger,
    (context, candidate): (&Value, &Value),
    (unit, part): (usize, &str),
    (wording, cites, output_tokens): (&Wording, bool, usize),
) -> Result<Input> {
    let (field, _) = section_of(candidate, unit)?;
    let failures = section_failures(context, unit);
    let mut ids: Vec<&str> = Vec::new();
    for id in failures.iter().flat_map(evidence_ids) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let table = context.get("evidence").and_then(Value::as_array);
    let held = ids
        .iter()
        .map(|id| -> Result<Passage> {
            let entry = table
                .into_iter()
                .flatten()
                .find(|passage| passage.get("id").and_then(Value::as_str) == Some(id))
                .ok_or_else(|| invalid("A section repair is missing its recorded evidence."))?;
            Ok(Passage {
                id: (*id).to_owned(),
                title: entry
                    .get("sourceTitle")
                    .and_then(Value::as_str)
                    .map(|title| Told(title.to_owned())),
                text: Told(lattice_core::shared::text::strip_scraped_chrome(
                    entry
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                )),
                source_index: Internal::of(entry.get("sourceIndex").and_then(Value::as_u64)),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let label = llm.count_tokens("[q0000] ");
    let passages = Packed::new(held, |passage| {
        let excerpt = passage.excerpt();
        let sentences = Quotes::of(excerpt.iter()).all().len();
        let shown = json!({"sourceTitle": passage.title, "text": passage.text.0});
        llm.count_tokens(&shown.to_string()) + 1 + sentences * label
    });
    let mut items: Vec<Failed> = Vec::new();
    let mut groups: Vec<(&str, Vec<&Value>)> = Vec::new();
    for failure in &failures {
        let sentence = failure
            .get("sentence")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match groups.iter_mut().find(|(known, _)| *known == sentence) {
            Some((_, group)) => group.push(failure),
            None => groups.push((sentence, vec![failure])),
        }
    }
    for (_, group) in groups {
        let named: Vec<String> = group
            .iter()
            .filter_map(|failure| failure.get("claimId").and_then(Value::as_str))
            .map(str::to_owned)
            .collect();
        let claims: Vec<Claim> = group
            .iter()
            .map(|failure| Claim {
                row: Told(row_of(failure)),
                evidence: Internal::of(
                    evidence_ids(failure)
                        .iter()
                        .filter_map(|id| ids.iter().position(|known| known == id))
                        .collect(),
                ),
            })
            .collect();
        items.push(failed_in(ledger, unit, named, claims, None));
    }
    let observed = observations(context)?;
    for example in section_examples(context, unit) {
        let Some(id) = example.get("claimId").and_then(Value::as_str) else {
            continue;
        };
        let execution = observed
            .iter()
            .find(|observation| {
                ledger
                    .example_claim(&observation.id)
                    .is_some_and(|claim| claim.0 == id)
            })
            .and_then(|observation| serde_json::to_value(observation).ok())
            .map(Told);
        items.push(failed_in(
            ledger,
            unit,
            vec![id.to_owned()],
            Vec::new(),
            execution,
        ));
    }
    let sections = section_context(candidate, field, unit);
    let history: Vec<Value> = context
        .get("repairHistory")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|finding| finding.get("unit").and_then(Value::as_u64) == Some(unit as u64))
        .cloned()
        .collect();
    let mut requirements = context.get("requirements").cloned().unwrap_or(Value::Null);
    if let Some(object) = requirements.as_object_mut() {
        object.remove("sources");
        object.remove("referenceCatalog");
    }
    Ok(Input {
        requirements: Told(requirements),
        sections: Told(sections),
        section: Told(only_section(candidate, part)),
        lesson: Internal::of(candidate.clone()),
        part: Internal::of(part.to_owned()),
        question: field == "questions",
        cites,
        items,
        passages,
        history: Told(history),
        wording: Internal::of(wording.clone()),
        output_tokens,
    })
}

// Bounded neighbour-section excerpts (~900 tokens total at ~4 chars/token) so
// surrounding context fits beside the `SectionRepair` target section, history,
// and packed evidence passages within the repair prompt window (`repair/contract.rs`).
const MAX_CONTEXT_SECTION_CHARS: usize = 800;
const MAX_TOTAL_SECTION_CONTEXT_CHARS: usize = 3_600;

/// Kind, title, and bounded surrounding body context of each block in the
/// lesson so claim repair sees adjacent explanations and contrasts without
/// duplicating the target section already shown in `candidate`.
fn section_context(candidate: &Value, field: &str, unit: usize) -> Vec<Value> {
    use crate::dto::LearningBlockKind;

    let Some(blocks) = candidate.get("blocks").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut entries: Vec<Value> = blocks
        .iter()
        .map(|block| json!({"kind": block.get("kind"), "title": block.get("title")}))
        .collect();
    let mut order: Vec<usize> = (0..blocks.len())
        .filter(|&index| !(field == "blocks" && index == unit))
        .collect();
    // Prioritize immediate neighbors first, then contrast/explanation/worked_example/recap.
    order.sort_by_key(|&index| {
        let neighbor = field == "blocks" && index.abs_diff(unit) == 1;
        let kind = blocks
            .get(index)
            .and_then(|block| block.get("kind"))
            .and_then(Value::as_str)
            .and_then(LearningBlockKind::parse);
        let rank = if neighbor {
            0
        } else if matches!(
            kind,
            Some(
                LearningBlockKind::Contrast
                    | LearningBlockKind::Explanation
                    | LearningBlockKind::WorkedExample
                    | LearningBlockKind::Recap
            )
        ) {
            1
        } else {
            2
        };
        (rank, index)
    });
    let mut remaining = MAX_TOTAL_SECTION_CONTEXT_CHARS;
    for index in order {
        if remaining == 0 {
            break;
        }
        let Some(body) = blocks
            .get(index)
            .and_then(|block| block.get("body"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
        else {
            continue;
        };
        let allowance = remaining.min(MAX_CONTEXT_SECTION_CHARS);
        let excerpt = lattice_core::shared::text::safe_truncate(body, allowance);
        let used = excerpt.chars().count();
        remaining = remaining.saturating_sub(used);
        if let Some(object) = entries.get_mut(index).and_then(Value::as_object_mut) {
            object.insert("context".into(), Value::String(excerpt));
        }
    }
    entries
}

/// The entries taken so far: one section's rows with each correction made.
pub(super) struct Taking<'a> {
    pub(super) input: &'a Input,
    pub(super) schema: &'a Value,
    pub(super) field: &'a str,
    pub(super) quotes: Quotes,
    pub(super) rows: Rows,
}

impl Taking<'_> {
    /// Takes the entry for `item`, or says why not.
    pub(super) fn settle(
        &mut self,
        item: &Failed,
        settled: Settled<Correction>,
    ) -> std::result::Result<(), String> {
        let correction = match settled {
            Settled::Answered(correction) => correction,
            Settled::Unanswered(Why::NoRoom) => return Err(NO_ROOM.to_owned()),
            Settled::Unanswered(why) => return Err(refusal(&ask::failed(&why))),
        };
        let part = self.input.part.value();
        let narrowed = narrowed(&self.rows, part, item, &correction.edits);
        if let Some(reason) = narrowed.put_back {
            return Err(reason);
        }
        let Some(remaining) = narrowed.remaining() else {
            return Err(NO_CHANGE.to_owned());
        };
        let mut trial = self.rows.clone();
        let held = Held {
            wording: self.input.wording.value(),
        };
        if let Err(left) = trial.take(remaining, &self.quotes, &held) {
            return Err(match left {
                Left::Met(words) => words,
                Left::Refused(reasons) => reasons.join(" "),
            });
        }
        let made = trial.value();
        let before = self.rows.value();
        if made == before {
            return Err(NO_CHANGE.to_owned());
        }
        if let Some(error) = self.unfit(&before, &made) {
            return Err(invalid(error).to_string());
        }
        self.rows = trial;
        Ok(())
    }

    /// Why the section of `made` may not stand in place of the one of `before`, when it may not.
    fn unfit(&self, before: &Value, made: &Value) -> Option<String> {
        let part = self.input.part.value();
        let before_section = before.pointer(part)?;
        let after_section = made.pointer(part)?;
        section_unfit(
            self.schema,
            SectionPart::from_field(self.field),
            before_section,
            after_section,
        )
    }
}

/// Which array of a lesson a repaired section belongs to.
#[derive(Clone, Copy)]
pub(in crate::lessons::content_verification) enum SectionPart {
    Block,
    Question,
}

impl SectionPart {
    pub(in crate::lessons::content_verification) fn from_field(field: &str) -> Self {
        if field == "questions" {
            Self::Question
        } else {
            Self::Block
        }
    }

    fn field(self) -> &'static str {
        match self {
            Self::Block => "blocks",
            Self::Question => "questions",
        }
    }
}

/// Why `after` may not stand in place of `before` under `schema` for `part`,
/// returning `None` when the section fits the schema and keeps its `kind`.
pub(in crate::lessons::content_verification) fn section_unfit(
    schema: &Value,
    part: SectionPart,
    before: &Value,
    after: &Value,
) -> Option<String> {
    let field = part.field();
    let item_schema = schema
        .pointer(&format!("/properties/{field}/items"))
        .cloned()
        .unwrap_or_else(|| json!({"type": "object"}));
    let validator = match jsonschema::JSONSchema::compile(&item_schema) {
        Ok(validator) => validator,
        Err(error) => {
            tracing::warn!(field, %error, "Invalid repair section schema");
            return Some(format!("Invalid repair schema: {error}"));
        }
    };
    if !validator.is_valid(after) {
        return Some(
            "The edited section does not match the lesson schema. Its prior draft is saved."
                .to_owned(),
        );
    }
    (before.get("kind") != after.get("kind"))
        .then(|| "A section repair changed its teaching or assessment role.".to_owned())
}
