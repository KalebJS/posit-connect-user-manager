# AGENTS.md

Guidance for working on `posit-access`, a Rust TUI for managing Posit Connect users, local
groups, and content access.

## What this is

- **Package:** `posit-connect-user-manager`
- **Binary:** `posit-access`
- **Target:** self-hosted Posit Connect (`https://connect.example.com/__api__/v1/...`)
- **Not** Posit Connect Cloud; its API and sharing model are different.

The reference project is `posit-connect-secrets-manager` (a sibling directory). This project
reuses its general TUI architecture (ratatui, crossterm, tokio events, TOML config) but the
domain model is different.

## Architecture

```
src/
  main.rs              terminal setup + event loop
  app.rs               app state, key handling, async events, tests
  store.rs             local groups, assignments, permissions ledger, dirty tracking
  sync.rs              pure desired-state planner and diff types
  config.rs            ~/.config/posit-access/config.toml
  util.rs              atomic 0600 writes, tilde expansion, URL normalization
  api/client.rs        Posit Connect HTTP client
  api/types.rs         User, ContentItem, Permission, Paginated<T>
  ui/                  ratatui layout, sidebar, status bar, pages, modals
scripts/mock_connect.py  in-memory Connect API for development
```

### Core model

- Users come from Connect via `GET /__api__/v1/users` (paginated, page size 500).
- Groups are **local**, stored in `access.json`. No `/v1/groups` calls.
- Assignments are local desired state: user → content or local group → content, with a role.
- A group assignment expands to its members at sync time.
- Effective role = highest role from a direct assignment or any assigned group.
- `managed_permissions` records the Connect permissions this tool created. Only those are
  ever updated or deleted.
- `dirty_apps` marks local changes not yet applied.

### Sync invariants

These are the most important things not to break:

1. Never update or delete an external (unmanaged) permission.
2. Never add, update, or delete a permission for the content owner (`owner_guid`), even if an
   old ledger entry exists for them.
3. If a managed permission was changed outside the tool, stop managing it rather than
   overwriting the change.
4. Apply adds and updates before removals.
5. Only remove a managed permission when the current permission ID and role still match the
   ledger.
6. Report conflicts instead of guessing.
7. The access file records its server URL; block sync on a mismatch.
8. Before applying, re-fetch permissions and recompute the plan. Never apply a stale plan;
   if the plan changed, return to the review modal.
9. Changing access type to `all` requires typing `public` before it can be confirmed.

### API endpoints

```
GET    /v1/users?page_number=&page_size=
GET    /v1/content
GET    /v1/content/{guid}/permissions
POST   /v1/content/{guid}/permissions
PUT    /v1/content/{guid}/permissions/{id}
DELETE /v1/content/{guid}/permissions/{id}
PATCH  /v1/content/{guid}                 {"access_type": "acl|logged_in|all"}
```

Auth header: `Authorization: Key <api_key>`.

## Commands

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build
```

Manual smoke test:

```bash
python3 scripts/mock_connect.py --port 8765
# configure server http://127.0.0.1:8765, API key dev
cargo run
```

Useful mock endpoints: `GET /debug`, and `/v1/groups` intentionally returns 404.

Pre-commit hooks are configured in `.pre-commit-config.yaml`:

```bash
pre-commit run --all-files
```

## Style

- Match the surrounding code and the existing match/if-let patterns.
- Keep state changes in `app.rs`; keep pure logic (desired roles, diff planning, ranking) in
  `store.rs` / `sync.rs` so it can be tested without HTTP.
- Every mutation should save the local file atomically and report a status message.
- Confirmation is required for destructive local changes and all Connect writes.
- Tests live in the module they cover. UI rendering tests use `ratatui::backend::TestBackend`.
- Do not add native Connect group support without an explicit product decision: the target
  instance may not have groups enabled.
