# Meridian Ledger

Meridian Ledger is a small billing, double-entry ledger, and dunning retry
service used for USD, EUR, and GBP settlement workflows.

## Architecture

- `config/defaults.toml` — operational defaults for grace periods, retries,
  payout cutoffs, webhook delivery timeouts, and tax basis points.
- `src/config.rs` — TOML-style config parser, plan-based grace-period overrides,
  timeout clamping, and exponential backoff calculation.
- `src/billing/mod.rs` — invoice tax calculation, overdue checks, and dunning
  scheduling.
- `src/ledger/mod.rs` — double-entry journal posting, balance verification,
  entry reversal, and payout cutoff evaluation.
- `src/scheduler/retry.rs` — retry scheduling and dead-letter transition rules.
- `db/schema.sql` — SQLite schema for invoices, journal entries, dunning jobs,
  and webhook deliveries.
- `db/queries.sql` — named SQL statements for due invoices, dunning queues,
  trial balances, and webhook audit logs.
- `web/client.ts` — TypeScript HTTP client for invoice summaries, dunning runs,
  and trial balances.
- `docs/webhooks.json` — outbound webhook event catalog and HMAC signing rules.

## Scope & Explicit Non-Goals

Meridian Ledger only supports fiat settlements in `USD`, `EUR`, and `GBP` over
SQLite and REST JSON endpoints. The following capabilities are intentionally
absent from this repository:

- No cryptocurrency, stablecoin, or USDC payout rails.
- No GraphQL schema or GraphQL endpoint.
- No SAML SSO, OAuth2, or RBAC permission subsystem.
- No multi-region active-active replication or Kafka event bus.
