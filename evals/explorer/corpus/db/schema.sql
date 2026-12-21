-- Meridian Ledger SQLite schema.

CREATE TABLE invoices (
    id TEXT PRIMARY KEY,
    customer_plan TEXT NOT NULL DEFAULT 'standard',
    subtotal_cents INTEGER NOT NULL CHECK (subtotal_cents > 0),
    tax_cents INTEGER NOT NULL CHECK (tax_cents >= 0),
    currency TEXT NOT NULL CHECK (currency IN ('USD', 'EUR', 'GBP')),
    due_day INTEGER NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('draft', 'open', 'paid', 'overdue', 'void')),
    created_at_epoch INTEGER NOT NULL
);

CREATE TABLE journal_entries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    reference_id TEXT NOT NULL,
    account_kind TEXT NOT NULL,
    debit_cents INTEGER NOT NULL CHECK (debit_cents >= 0),
    credit_cents INTEGER NOT NULL CHECK (credit_cents >= 0),
    currency TEXT NOT NULL CHECK (currency IN ('USD', 'EUR', 'GBP')),
    is_reversal INTEGER NOT NULL DEFAULT 0 CHECK (is_reversal IN (0, 1)),
    posted_at_epoch INTEGER NOT NULL
);

CREATE TABLE dunning_jobs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    invoice_id TEXT NOT NULL REFERENCES invoices(id) ON DELETE CASCADE,
    attempt INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL CHECK (status IN ('pending', 'processing', 'succeeded', 'dead_letter')),
    run_after_epoch INTEGER NOT NULL,
    last_error TEXT
);

CREATE INDEX idx_dunning_jobs_due
    ON dunning_jobs (status, run_after_epoch, id);

CREATE TABLE webhook_deliveries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    event_type TEXT NOT NULL,
    target_url TEXT NOT NULL,
    http_status INTEGER,
    duration_ms INTEGER NOT NULL,
    delivered_at_epoch INTEGER NOT NULL
);
