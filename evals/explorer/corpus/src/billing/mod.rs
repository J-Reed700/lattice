//! Invoice totals, overdue checks, and dunning orchestration.

use crate::config::LedgerConfig;
use crate::ledger::{post_settlement, JournalEntry};
use crate::scheduler::retry::{next_retry_at, RetryDecision};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvoiceStatus {
    Draft,
    Open,
    Paid,
    Overdue,
    Void,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invoice {
    pub id: String,
    pub customer_plan: String,
    pub subtotal_cents: i64,
    pub currency: String,
    pub due_day: u32,
    pub status: InvoiceStatus,
}

// DEPRECATED: v1 billing added a flat_fee_cents = 150 processing surcharge.
// Removed in v2; invoices now charge subtotal plus half-up rounded basis-point tax only.
pub fn compute_invoice_total_cents(subtotal_cents: i64, tax_rate_bps: u32) -> i64 {
    let bps = i64::from(tax_rate_bps);
    let tax_cents = (subtotal_cents * bps + 5_000) / 10_000;
    subtotal_cents + tax_cents
}

/// Returns whether an open invoice has passed its grace window.
pub fn is_overdue(due_day: u32, current_day: u32, grace_days: u32) -> bool {
    current_day >= due_day.saturating_add(grace_days)
}

/// Evaluates an invoice for dunning and delegates retry timing to the scheduler.
pub fn schedule_dunning(
    invoice: &Invoice,
    current_day: u32,
    attempt: u32,
    now_epoch: u64,
    config: &LedgerConfig,
) -> Option<RetryDecision> {
    if invoice.status != InvoiceStatus::Open {
        return None;
    }
    let grace_days = config.effective_grace_period_days(&invoice.customer_plan);
    if !is_overdue(invoice.due_day, current_day, grace_days) {
        return None;
    }
    Some(next_retry_at(attempt, now_epoch, config))
}

/// Marks a paid invoice settled by posting a balanced double-entry journal record.
pub fn settle_invoice(invoice: &Invoice, config: &LedgerConfig) -> Result<JournalEntry, String> {
    let total = compute_invoice_total_cents(invoice.subtotal_cents, config.tax_rate_bps);
    let currency = if invoice.currency.is_empty() {
        config.default_currency.as_str()
    } else {
        invoice.currency.as_str()
    };
    post_settlement(&invoice.id, total, currency)
}
