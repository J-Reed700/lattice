//! The bookkeeping of a section repair's remaining work: which claims it is
//! for, which the user resolved meanwhile, and what is left after a request.
use super::claim_ledger::ClaimLedger;
use super::*;
use crate::model_call::ErrorClass;
use lattice_core::domain::learning::acceptance::AcceptancePolicy;
use lattice_core::domain::learning::claim_review::ClaimId;

/// The claim ids of `items` (failed claims or example claims).
pub(super) fn claim_ids(items: &[Value]) -> Vec<ClaimId> {
    items
        .iter()
        .filter_map(|item| item.get("claimId").and_then(Value::as_str))
        .map(|id| ClaimId(id.to_owned()))
        .collect()
}

/// The example claims recorded for `unit`.
pub(super) fn section_examples(context: &Value, unit: usize) -> Vec<Value> {
    context
        .get("exampleClaims")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|example| example.get("unit").and_then(Value::as_u64) == Some(unit as u64))
        .cloned()
        .collect()
}

/// Whether a section repair's failure is its answer's, so the claims it was
/// for use their attempt and the loop goes on (§3 `Rejected`), rather than an
/// outage or a cancellation, which stop the job.
pub(super) fn unmade(error: &AppError) -> bool {
    matches!(
        ErrorClass::of(error),
        ErrorClass::Unusable | ErrorClass::DoesNotFit
    )
}

/// Takes a sent group's claims, and with the section's first request its
/// failed examples, out of the work that remains. The group's claims are the
/// section's next ones in recorded order.
pub(super) fn drop_group(context: &mut Value, unit: usize, sent: usize, first: bool) {
    let Some(object) = context.as_object_mut() else {
        return;
    };
    if let Some(items) = object.get_mut("failedClaims").and_then(Value::as_array_mut) {
        let mut settled = 0;
        items.retain(|item| {
            let ours = item.get("unit").and_then(Value::as_u64) == Some(unit as u64);
            let keep = !ours || settled >= sent;
            settled += usize::from(ours && !keep);
            keep
        });
    }
    if first {
        for key in ["executions", "exampleClaims"] {
            if let Some(items) = object.get_mut(key).and_then(Value::as_array_mut) {
                items.retain(|item| item.get("unit").and_then(Value::as_u64) != Some(unit as u64));
            }
        }
    }
}

/// Withdraws from the remaining work every claim the ledger no longer lets
/// the machine repair, and returns them (§9).
pub(super) fn withdraw_resolved(
    context: &mut Value,
    ledger: &ClaimLedger,
    policy: &dyn AcceptancePolicy,
) -> Vec<ClaimId> {
    withdraw(context, |id| !ledger.may_repair(policy, id))
}

/// Withdraws from the remaining work every claim `gone` names, and the
/// executions of examples no claim tracks any more; returns the claims.
pub(super) fn withdraw(context: &mut Value, gone: impl Fn(&ClaimId) -> bool) -> Vec<ClaimId> {
    let mut withdrawn = Vec::new();
    let Some(object) = context.as_object_mut() else {
        return withdrawn;
    };
    for key in ["failedClaims", "exampleClaims"] {
        if let Some(items) = object.get_mut(key).and_then(Value::as_array_mut) {
            items.retain(|item| {
                let Some(id) = item.get("claimId").and_then(Value::as_str) else {
                    return true;
                };
                let id = ClaimId(id.to_owned());
                let keep = !gone(&id);
                if !keep {
                    withdrawn.push(id);
                }
                keep
            });
        }
    }
    let examples: Vec<Value> = object
        .get("exampleClaims")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if let Some(items) = object.get_mut("executions").and_then(Value::as_array_mut) {
        items.retain(|item| {
            examples
                .iter()
                .any(|example| example.get("unit") == item.get("unit"))
        });
    }
    withdrawn
}

/// The claims a repair context was sent for: its failed claims and examples.
pub(super) fn context_claims(context: &Value) -> Vec<ClaimId> {
    ["failedClaims", "exampleClaims"]
        .into_iter()
        .filter_map(|key| context.get(key).and_then(Value::as_array))
        .flat_map(|items| claim_ids(items))
        .collect()
}

/// The claims the remaining repair work is for.
pub(super) fn ledger_targets(context: &Value) -> usize {
    ["failedClaims", "exampleClaims"]
        .iter()
        .filter_map(|key| context.get(*key).and_then(Value::as_array))
        .map(Vec::len)
        .sum()
}

/// A saved repair's work, less the claims (and matching example executions)
/// the user resolved while the job was away (§9 Restart); `None` when nothing
/// of it is left to send.
pub(super) fn still_repairable(
    ledger: &ClaimLedger,
    policy: &dyn AcceptancePolicy,
    mut context: Value,
) -> Option<Value> {
    let keep = |item: &Value| {
        item.get("claimId")
            .and_then(Value::as_str)
            .is_some_and(|id| ledger.may_repair(policy, &ClaimId(id.to_owned())))
    };
    let mut kept_examples = Vec::new();
    if let Some(items) = context
        .get_mut("exampleClaims")
        .and_then(Value::as_array_mut)
    {
        kept_examples = items.iter().map(&keep).collect();
        items.retain(&keep);
    }
    let kept_units: std::collections::HashSet<u64> = context
        .get("exampleClaims")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("unit").and_then(Value::as_u64))
        .collect();
    if let Some(executions) = context.get_mut("executions").and_then(Value::as_array_mut) {
        if executions.len() == kept_examples.len() {
            let mut flags = kept_examples.into_iter();
            executions.retain(|_| flags.next().unwrap_or(false));
        } else {
            executions.retain(|item| {
                item.get("unit")
                    .and_then(Value::as_u64)
                    .is_some_and(|unit| kept_units.contains(&unit))
            });
        }
    }
    let examples = context
        .get("exampleClaims")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty());
    let claims = context.get_mut("failedClaims")?.as_array_mut()?;
    claims.retain(keep);
    (!claims.is_empty() || examples).then_some(context)
}
