-- Named SQL queries executed by Meridian Ledger services.

-- name: find_due_invoices
SELECT id, customer_plan, subtotal_cents, tax_cents, currency, due_day
FROM invoices
WHERE status = 'open'
  AND due_day <= :cutoff_day
ORDER BY due_day ASC, id ASC
LIMIT :batch_size;

-- name: insert_dunning_job
INSERT INTO dunning_jobs (invoice_id, attempt, status, run_after_epoch, last_error)
VALUES (:invoice_id, :attempt, 'pending', :run_after_epoch, :last_error);

-- name: claim_next_dunning_job
SELECT id, invoice_id, attempt, run_after_epoch
FROM dunning_jobs
WHERE status = 'pending'
  AND run_after_epoch <= :now_epoch
ORDER BY run_after_epoch ASC, id ASC
LIMIT :batch_size;

-- name: ledger_trial_balance
SELECT currency,
       account_kind,
       SUM(debit_cents) AS total_debits,
       SUM(credit_cents) AS total_credits
FROM journal_entries
GROUP BY currency, account_kind
ORDER BY currency ASC, account_kind ASC;

-- name: record_webhook_delivery
INSERT INTO webhook_deliveries (event_type, target_url, http_status, duration_ms, delivered_at_epoch)
VALUES (:event_type, :target_url, :http_status, :duration_ms, :delivered_at_epoch);
