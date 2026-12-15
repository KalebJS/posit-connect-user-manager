# AGENTS.md

Guidance for working on `posit-access`, a Rust TUI for managing Posit Connect users, local
groups, and content access.

## What this is

- **Package:** `posit-connect-user-manager`; **binary:** `posit-access`; **MSRV:** Rust 1.88.
- **Target:** self-hosted Posit Connect (`https://connect.example.com/__api__/v1/...`).
- **Not** Posit Connect Cloud; its API and sharing model are different.
- A sibling reference project is `../20.21 posit-connect-secrets-manager`. It shares the
  general TUI architecture (ratatui, crossterm, tokio events, TOML config), not the domain
  model.
- Python wheels are packaged with maturin (`pyproject.toml`, `bindings = "bin"`).

## Architecture

```
src/
  main.rs              CLI flags, terminal guard, tokio event loop (keys/messages/250ms tick)
  app.rs               app state, key handling, async tasks/events, sync state machine, tests
  store.rs             local groups, assignments, permissions ledger, dirty tracking
  sync.rs              pure desired-state planner and diff/conflict types
  config.rs            ~/.config/posit-access/config.toml (server, API key, access path, theme)
  error.rs             AppError
  util.rs              atomic 0600 writes, tilde expansion, server URL normalization
  api/client.rs        Posit Connect HTTP client (+ TLS CA env vars)
  api/types.rs         User, ContentItem, Permission, Paginated<T>
  ui/                  ratatui layout, sidebar, status bar, pages, modals, themes
scripts/mock_connect.py  in-memory Connect API for development
```

### Core model

- Users and content come from Connect; users are paginated (`page_size=500`). The client
  accepts either a plain JSON array or a `{results, total}` wrapper depending on Connect
  version.
- Groups are **local**, stored in `access.json`. Never call `/v1/groups`; the mock server
  deliberately returns 404 for it.
- Assignments are local desired state: user → content or local group → content, with role
  `viewer`, `reviewer`, or `owner`. A group expands to its members at sync time; the highest
  role from direct or group sources wins (`role_rank`: `owner`/`author`/`publisher` > `reviewer`
  > `viewer`).
- `managed_permissions` records the Connect permissions this tool created. Only those are
  ever updated or deleted.
- `dirty_apps` marks local changes not yet applied; successful apply clears them.
- Config and access files use `~/.config/posit-access/` regardless of OS and are written
  atomically with mode `0600` on Unix. Both are human-editable, but `access.json` has no
  cross-process lock: editing it while the TUI runs is overwritten on next save.
- `server_url` in `access.json` is compared leniently (trim/case/trailing slash) against
  config; a mismatch blocks sync and access-type changes until the access path is fixed.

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
   if the plan changed, return to the review modal (`plans_equivalent` compares ops,
   conflicts, and errors).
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

Auth header: `Authorization: Key <api_key>`. Base URL normalization accepts a server URL
with or without `/__api__` or `/v1`. Adds send `send_email: false`. Deleting a permission
that already returns 404 is treated as success (idempotent). Corporate CA trust is loaded
from `SSL_CERT_FILE` or `*.pem` files in `SSL_CERT_DIR`.

## Commands

CI (`.github/workflows/ci.yaml`) runs, in order:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Single test / module filter: `cargo test sync::tests::owner_guid_does_not_protect_other_collaborators`.
All tests are inline `#[cfg(test)]` modules; HTTP client tests use `wiremock`, UI tests use
`ratatui::backend::TestBackend`, and app tests use temp access paths.

Manual smoke test:

```bash
python3 scripts/mock_connect.py --port 8765
# configure server http://127.0.0.1:8765, API key dev
cargo run
```

Mock has seeded users/content; any API key other than `dev` returns 401. `GET /debug` dumps
in-memory state (`curl http://127.0.0.1:8765/debug | python3 -m json.tool`).

Pre-commit hooks (`.pre-commit-config.yaml`):

```bash
pre-commit run --all-files
```

Hooks also include commitizen `commitizen-branch` at pre-push. Use Conventional Commits.
Versioning is Commitizen-driven (`pyproject.toml`): `cz bump` updates `Cargo.toml`,
`Cargo.lock`, and `CHANGELOG.md`. Pushing tags matching `v*` or `[0-9]*` triggers the
maturin/PyPI release workflow.

## Style

- Match the surrounding code and the existing match/if-let patterns.
- Keep state changes in `app.rs`; keep pure logic (desired roles, diff planning, ranking) in
  `store.rs` / `sync.rs` so it can be tested without HTTP.
- Every mutation should save the local file atomically and report a status message.
- Confirmation is required for destructive local changes and all Connect writes.
- Tests live in the module they cover. UI rendering tests use `ratatui::backend::TestBackend`.
- Do not add native Connect group support without an explicit product decision: the target
  instance may not have groups enabled.
