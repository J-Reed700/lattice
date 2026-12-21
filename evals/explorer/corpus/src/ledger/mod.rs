//! Double-entry journal posting and payout cutoff checks.

pub const SUPPORTED_CURRENCIES: [&str; 3] = ["USD", "EUR", "GBP"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountKind {
    CashClearing,
    AccountsReceivable,
    RevenueRecognized,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostingLine {
    pub account: AccountKind,
    pub debit_cents: i64,
    pub credit_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalEntry {
    pub reference_id: String,
    pub currency: String,
    pub lines: Vec<PostingLine>,
    pub is_reversal: bool,
}

pub fn verify_balanced(entry: &JournalEntry) -> bool {
    let debits: i64 = entry.lines.iter().map(|line| line.debit_cents).sum();
    let credits: i64 = entry.lines.iter().map(|line| line.credit_cents).sum();
    debits > 0 && debits == credits
}

pub fn post_settlement(
    invoice_id: &str,
    amount_cents: i64,
    currency: &str,
) -> Result<JournalEntry, String> {
    if amount_cents <= 0 {
        return Err("settlement amount must be positive".to_string());
    }
    if !SUPPORTED_CURRENCIES.contains(&currency) {
        return Err(format!("unsupported currency: {currency}"));
    }
    let entry = JournalEntry {
        reference_id: invoice_id.to_string(),
        currency: currency.to_string(),
        lines: vec![
            PostingLine {
                account: AccountKind::CashClearing,
                debit_cents: amount_cents,
                credit_cents: 0,
            },
            PostingLine {
                account: AccountKind::AccountsReceivable,
                debit_cents: 0,
                credit_cents: amount_cents,
            },
        ],
        is_reversal: false,
    };
    if !verify_balanced(&entry) {
        return Err("unbalanced journal entry".to_string());
    }
    Ok(entry)
}

pub fn reverse_entry(original: &JournalEntry) -> JournalEntry {
    let swapped = original
        .lines
        .iter()
        .map(|line| PostingLine {
            account: line.account,
            debit_cents: line.credit_cents,
            credit_cents: line.debit_cents,
        })
        .collect();
    JournalEntry {
        reference_id: format!("rev:{}", original.reference_id),
        currency: original.currency.clone(),
        lines: swapped,
        is_reversal: true,
    }
}

/// Checks whether a local wall-clock hour falls before the UTC payout cutoff.
pub fn is_before_payout_cutoff(
    local_hour: i32,
    utc_offset_hours: i32,
    cutoff_hour_utc: i32,
) -> bool {
    let utc_hour = (local_hour + utc_offset_hours).rem_euclid(24);
    utc_hour < cutoff_hour_utc
}
