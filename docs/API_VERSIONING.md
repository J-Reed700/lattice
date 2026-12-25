# API and IPC versioning

**Last updated:** 2026-12-24

Lattice currently has three programmatic surfaces with different compatibility
boundaries:

1. the desktop application's Tauri IPC contract, which ships with its renderer;
2. the headless Memory Hub Streamable HTTP MCP surface in `crates/lattice-mcp/`
   (hosted by `crates/lattice-desktop/src/bin/lattice-hub.rs`, with the
   standalone stdio bridge in `crates/lattice-mcp-stdio/`);
3. the optional Rust sync-service scaffold in `crates/lattice-sync/`, which exposes HTTP
   routes under `/v1/sync` but is not connected to the desktop application.

None of these surfaces is a supported third-party desktop plugin API.

## Desktop IPC

The renderer calls Rust through Tauri commands. The frontend and backend ship in
the same application build and change together, so this internal contract does
not have a URL or semantic API version.

`src/lib/bindings.ts` is generated from the Rust command types:

```bash
npm run bindings:generate
npm run bindings:check
```

The repository also checks the hand-maintained IPC wrappers and command
registration:

```bash
npm run contracts:check
npm run contracts:commands
```

A command change must update its Rust handler, plugin registration, Tauri
permission, binding export inventory, generated binding, and frontend call site
in the same change. The detailed checklist is in
[Function Calling Implementation Guide](FUNCTION_CALLING_IMPLEMENTATION_GUIDE.md#adding-or-changing-an-ipc-command).

Because Lattice is pre-release, old desktop builds are not promised
compatibility with a newer backend or renderer. A released application always
uses the IPC implementation bundled with that release.

## Memory Hub Streamable HTTP MCP

`crates/lattice-mcp/` exposes the stateless Streamable HTTP MCP router for the
memory hub (`crates/lattice-hub/`), hosted by the `lattice-hub` binary
(`crates/lattice-desktop/src/bin/lattice-hub.rs`) and reachable from stdio-only
MCP clients through `crates/lattice-mcp-stdio/`.

Its current routes (source of truth:
[`crates/lattice-mcp/src/protocol.rs`](../crates/lattice-mcp/src/protocol.rs)) are:

- `POST /mcp` — authenticated JSON-RPC 2.0 endpoint supporting MCP protocol
  revisions `2025-06-18`, `2025-03-26`, and `2024-11-05` with no
  `Mcp-Session-Id` requirement (1 MiB request body limit)
- `GET|HEAD|PUT /v1/blobs/{sha256}` — authenticated streaming content-addressed
  blob transfer
- `GET /v1/sync/documents` — authenticated paginated document manifest for
  hub-to-local pull sync (requires `Capability::Sync`)
- `GET /v1/sync/memories` — authenticated paginated memory sync feed with
  explicit status tombstones (requires `Capability::Sync`)
- `DELETE /v1/proposals/{id}` — authenticated proposal withdrawal
- `GET /health` — minimal unauthenticated liveness check (`{"status":"ok"}`)

Every route runs `OriginHostPolicy` (DNS-rebinding and browser CSRF/CORS guard)
before bearer-token authentication (`Authorization: Bearer …`), and all
authenticated routes reject unauthorized requests before buffering body bytes.
Protocol version negotiation on `/mcp` follows the MCP specification via
`initialize` and the `MCP-Protocol-Version` header; `/v1/*` routes remain
pre-release and update in lockstep with `lattice-hub` and `lattice-mcp-stdio`.

## Sync HTTP scaffold

[`crates/lattice-sync/`](../crates/lattice-sync/README.md) contains an implemented Axum service
scaffold. The desktop application does not call it yet. Its current routes are:

- `GET /healthz`
- `POST /v1/sync/devices/register`
- `POST /v1/sync/push`
- `POST /v1/sync/pull`
- `POST /v1/sync/ack`
- `POST /v1/sync/conflicts/resolve`
- `GET /v1/sync/status/{device_id}`

The route registration is the source of truth:
[`crates/lattice-sync/src/http/mod.rs`](../crates/lattice-sync/src/http/mod.rs) and
[`crates/lattice-sync/src/http/routes/sync.rs`](../crates/lattice-sync/src/http/routes/sync.rs).

`v1` is the current route namespace, not a production stability or support
promise. While the service remains a disconnected scaffold, request and response
shapes may change without a deprecation window. Any such change must update the
route types, service and persistence tests, and `crates/lattice-sync/README.md` together.

Once the desktop app or an external client depends on the service, incompatible
changes require a new major route namespace. Removing or renaming routes,
changing required fields or field types, changing authentication semantics, or
changing the meaning of an existing response counts as incompatible. Additive
optional fields and new routes may remain in the same major version when old
clients can safely ignore them.

The scaffold currently uses one server-configured bearer token and tenant. It
does not implement version-discovery headers, deprecation or sunset headers, a
plugin API, multi-tenant identity-provider authentication, or a published
support/EOL schedule.

## Verification

Desktop contract checks run from the repository root:

```bash
npm run bindings:check
npm run contracts:check
npm run contracts:commands
```

Memory Hub MCP checks run from the repository root:

```bash
cargo test -p lattice-hub -p lattice-mcp -p lattice-mcp-stdio --lib
```

Sync service checks run from its crate:

```bash
cd crates/lattice-sync
cargo test --lib
```

PostgreSQL persistence contracts are opt-in because they require a disposable
database:

```bash
cd crates/lattice-sync
cargo test --test sync_persistence -- --ignored
```
