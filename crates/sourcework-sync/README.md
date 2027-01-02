# sourcework-sync (Sync Service)

Standalone PostgreSQL-backed sync service for Sourcework with zero-knowledge
E2EE envelopes, content-addressed encrypted delta chunks, per-device bearer
authentication with instant revocation, keyset conflict pagination, and
real-time SSE wakeups.

## What is implemented

- `axum` HTTP service with:
  - `GET /healthz`
  - `POST /v1/sync/devices/register` (supports optional per-device `device_token` & `public_key`)
  - `POST /v1/sync/devices/{device_id}/revoke` (instant per-device token revocation)
  - `POST /v1/sync/push` (plaintext or zero-knowledge E2EE `envelope` payloads)
  - `POST /v1/sync/pull` (sequence cursor + keyset conflict `cursor` / `next_cursor`)
  - `GET /v1/sync/conflicts` (keyset-paginated pending conflicts via `?cursor=&limit=`)
  - `POST /v1/sync/ack`
  - `POST /v1/sync/conflicts/resolve` (supports plaintext `merged_content` or E2EE `merged_envelope`)
  - `GET /v1/sync/status/{device_id}`
  - `PUT /v1/sync/chunks/{chunk_hash}` (SHA-256 verified content-addressed encrypted chunk upload)
  - `GET /v1/sync/chunks/{chunk_hash}` (encrypted chunk download)
  - `HEAD /v1/sync/chunks/{chunk_hash}` (encrypted chunk existence/length probe)
  - `GET /v1/sync/stream` (`text/event-stream` SSE real-time delta push with `Last-Event-ID` / `since_seq` & keepalive)
- Layered modules: HTTP routes/auth, sync service/events/crypto, repository trait, PostgreSQL persistence & `LISTEN/NOTIFY` bridge.
- PostgreSQL schema/migrations (`0001`–`0004`) for:
  - `devices` & `sync_devices` (SHA-256 hashed per-device bearer tokens + `revoked_at`)
  - `user_sync_sequences` (O(1) per-user monotonic high-watermark counter)
  - `document_heads` & `document_ops` (UUIDv7 `op_id`, optional E2EE `ciphertext`/`nonce`/`key_epoch`/`aad_version`/`chunk_refs`)
  - `encrypted_chunks` (per-user content-addressed encrypted FastCDC delta chunks)
  - `device_checkpoints`
  - `conflicts` (keyset-paginated `(created_at, id)` over `idx_conflicts_user_status`, optional E2EE columns)
  - `outbox` + transactional `pg_notify('sourcework_sync_events', ...)`
- Idempotent write key: `(user_id, device_id, client_op_id)`.
- Per-user advisory lock `'sourcework-sync-push:' || user_id` serializing pushes and conflict resolutions.

## Limitations

- The desktop app does not call this service yet.
- Only document content and titles in an `envelope` are hidden from the server.
  It still sees paths, sizes, times and versions, and plaintext pushes are still
  accepted. `content_hash` on an encrypted change is the digest of the
  ciphertext.
- `API_BEARER_TOKEN` maps to one server-configured tenant and can register and
  act as any of its devices. Revoking a device does not stop a holder of that
  token, so register devices for their owner rather than handing it out. Use an
  identity provider with verified tenant claims before serving independent users.
- Conflict detection compares base versions only. An update or delete must send
  the `base_version` it was made against; a create may leave it out.
- Resolving a conflict with the local or a merged version is refused with 409 if
  the document has changed since; pull it and resolve again, passing its version
  as `head_version`.
- Pull leaves out a device's own changes, including conflicts it resolved.
- Chunks are never deleted, and a push may name chunks that are not uploaded yet.
- The outbox is only written; nothing publishes it yet.

## Upgrading

Stop every running instance before starting one with migration `0004`. Older
versions take a different per-user lock and do not advance
`user_sync_sequences`, so running both would hide or reorder changes.

## Local run

1. Copy env file:

```bash
cp .env.example .env
```

2. Generate and set a private bearer token, and configure the tenant identity
   for the bootstrap/fallback static token:

```bash
openssl rand -hex 32
```

Put the output in `API_BEARER_TOKEN` and set `API_USER_ID` to the server-side
tenant/user ID. The API rejects startup if the token is absent or shorter than
32 bytes, or if the user ID is not positive. Per-device bearer tokens can be
registered via `POST /v1/sync/devices/register` (stored strictly as SHA-256
digests in `sync_devices`) and instantly revoked via
`POST /v1/sync/devices/{device_id}/revoke`.

3. Ensure Postgres is running and `DATABASE_URL` points to it.

`HOST` defaults to `127.0.0.1`, `PORT` to `8080`, `MAX_DB_CONNECTIONS` to `20`,
`RUN_MIGRATIONS` to `true`, and `ENABLE_PG_NOTIFY_BRIDGE` to `true`. Set
`CORS_ALLOWED_ORIGINS` to a comma-separated list of exact application origins;
wildcard origins are rejected.

4. Start service:

```bash
cargo run
```

## Verification

- `cargo test --lib` runs database-free service, crypto, event-hub, and HTTP router contract tests.
- `cargo test --test sync_persistence --test sync_repository_reads -- --ignored` runs PostgreSQL contracts when `DATABASE_URL` points to a disposable test server.
- CI runs both suites with PostgreSQL 16 alongside `cargo clippy --keep-going --all-targets`, `cargo fmt --all -- --check`, and `cargo audit --deny yanked`.
