<p align="center">
  <img src="docs/assets/banner.png" alt="posit-access — terminal UI for Posit Connect users, local groups, and content access" width="100%">
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-e5c07b?style=flat-square" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/rust-1.88%2B-d19a66?style=flat-square&logo=rust&logoColor=white" alt="Rust 1.88+">
  <img src="https://img.shields.io/badge/Posit-Connect-61afef?style=flat-square" alt="Posit Connect">
  <img src="https://img.shields.io/badge/interface-terminal-98c379?style=flat-square" alt="Terminal UI">
</p>

# posit-access

A terminal UI for managing **Posit Connect** users, local groups, and content access.

The Connect dashboard is fine for one-off sharing. This tool is for managing access in
bulk: define groups of users locally, assign those groups (or individual users) to
applications, review a safe diff, and apply it.

<p align="center">
  <img src="docs/screenshots/applications.png" alt="Applications view showing owner/contributor apps, expanded local group and user assignments, access types, and pending changes" width="100%">
</p>

<p align="center"><em>Applications: local group and user assignments, access types, and pending changes at a glance.</em></p>

## What it does

- **Users** — browse every Connect user, with role, email, locked/unconfirmed state, and
  local group memberships
- **Groups** — define groups locally (`~/.config/posit-access/access.json`); no dependency
  on Posit Connect's native groups
- **Applications** — assign a user or a local group to content with `viewer`, `reviewer`, or
  `owner` (collaborator) access; apps where the API key is owner/contributor are grouped in a
  top section
- **Safe sync** — local edits are staged. `Ctrl+U` shows a diff of adds, updates, removals,
  and conflicts before anything changes in Connect
- **Live ACL inspection** — `p` shows the permissions that actually exist on Connect and
  marks them as managed by this tool or external
- **Access type changes** — switch content between specific users/groups, all signed-in
  users, and public access with clear warnings

## Screenshots

### Sync plan

Review adds, updates, removals, and conflicts before anything changes in Connect.

<p align="center">
  <img src="docs/screenshots/sync-plan.png" alt="Sync plan showing 8 adds, 1 update, 1 removal, a conflict left untouched, and an inactive ACL warning" width="100%">
</p>

### Live ACL

Inspect the permissions that actually exist on Connect and see which ones are managed by
this tool versus external.

<p align="center">
  <img src="docs/screenshots/live-acl.png" alt="Live ACL popup for Sales Dashboard marking owner and external permissions plus one managed permission" width="100%">
</p>

### Users and local groups

Browse Connect users with their local group memberships, and manage local groups and their
members.

<p align="center">
  <img src="docs/screenshots/users.png" alt="Users view with local group memberships expanded" width="100%">
</p>

<p align="center">
  <img src="docs/screenshots/groups.png" alt="Groups view with local groups and members expanded" width="100%">
</p>

### Access types

Switch content between specific users/groups, all signed-in users, and public access with
clear warnings.

<p align="center">
  <img src="docs/screenshots/access-type.png" alt="Access type picker for Sales Dashboard showing acl, logged_in, and all options" width="100%">
</p>

## How local groups work

Posit Connect's native groups are not used. A "group" here is a list of Connect users stored
by `posit-access`.

When a local group is assigned to an application, the sync expands the group to its members
and grants each member an individual Connect permission. The highest role from any source
wins; a user who is both directly assigned and in an assigned group gets the stronger role.

A local ledger records the Connect permissions that `posit-access` created. Only those
permissions are ever updated or deleted. Permissions granted in the Connect dashboard are
shown as **external** and are left alone.

## Install

```bash
uv tool install posit-connect-user-manager
```

Or from source (requires a Rust toolchain):

```bash
uv tool install git+https://github.com/KalebJS/posit-connect-user-manager
# or
cargo install --git https://github.com/KalebJS/posit-connect-user-manager
```

`posit-access` is a full-screen TUI and requires an interactive terminal. `posit-access
--help` and `posit-access --version` work anywhere.

## Getting started

1. Run `posit-access`.
2. Open **Settings** (`Tab`, then `j`/`k` and `l`/`Enter`).
3. Enter:
   - **Server URL** — e.g. `https://connect.example.com`
   - **API Key** — a key for the user whose access you want to manage
   - **Access File Path** — defaults to `~/.config/posit-access/access.json`
4. Users and applications load automatically on startup; press `Ctrl+P` to refresh.
5. Create a group on the **Groups** page (`n`), add members (`a`).
6. On **Applications**, select an app and press `a` to assign a user or local group.
7. Press `Ctrl+U` to review and apply the pending changes.

Config is stored at `~/.config/posit-access/config.toml`. Both the config and access files
are written with mode `0600` on Unix.

### API key permissions

The key's user must be able to list users and manage the content's access list. The simplest
choice is an Administrator API key. A Publisher key works for users and content it owns or
collaborates on.

| Capability | Permission |
|---|---|
| List users | `users:read` |
| See content | `content:read`, or ownership/collaboration |
| Change content permissions | `content:update-permissions`, or ownership/collaboration |
| Change access type | `content:update`, or ownership/collaboration |

No `groups:*` permissions are required. Native Connect group permissions that already exist
on content are displayed as external and are never modified.

Corporate TLS: set `SSL_CERT_FILE` (PEM file) or `SSL_CERT_DIR` (directory of `*.pem` files)
to trust a private CA.

## Pages and keybindings

### Global

| Key | Action |
|---|---|
| `Tab` | Toggle sidebar / content focus |
| `q` / `Ctrl+C` | Quit |
| `Ctrl+P` | Refresh users and applications from Connect |
| `Ctrl+U` | Open the sync plan (staged access changes) |
| `j` / `↓` | Move down |
| `k` / `↑` | Move up |
| `g` / `G` | Jump to top / bottom |
| `h` / `←` / `Esc` | Return to the sidebar |
| `l` / `→` / `Enter` | Enter the content pane from the sidebar |
| `f` or `/` | Fuzzy filter the current list |
| `F` | Clear the filter |

### Users

| Key | Action |
|---|---|
| `Enter` / `Space` | Expand / collapse local group memberships |
| `a` | Add the selected user to a local group |
| `d` on a group row | Remove that group membership |

### Groups (local)

| Key | Action |
|---|---|
| `Enter` / `Space` | Expand / collapse members |
| `n` | Create a group |
| `r` | Rename a group |
| `a` | Add a Connect user to the group |
| `d` on a group row | Delete the group |
| `d` on a member row | Remove the member |

### Applications

| Key | Action |
|---|---|
| `Enter` / `Space` | Expand / collapse local assignments |
| `a` | Assign a user or local group |
| `Enter` / `r` on an assignment row | Change the role |
| `d` on an assignment row | Remove the assignment |
| `t` | Change the content's access type |
| `p` | Inspect the live Connect ACL |
| `Ctrl+U` | Review and apply pending changes |

### Sync plan

| Key | Action |
|---|---|
| `Enter` / `y` | Apply the plan |
| `Esc` / `n` | Cancel without changing Connect |
| `Esc` while planning | Cancel the in-flight plan |

### Pickers and modals

Type to filter, `j`/`k` to move, `Enter` to choose, `Esc` to cancel. Confirmation modals use
`Enter`/`y` to confirm and `Esc`/`n` to cancel.

## Safety model

- **External permissions are never modified.** Only permissions recorded in the local
  ledger are updated or deleted. If Connect has a lower role for a user than the local
  assignment wants, the sync plan reports a conflict and skips it.
- **The content owner is never touched.** The owner is never added, updated, or removed by
  the sync, even if an old ledger entry exists for them. Ownership transfer is out of scope.
- **Managed permissions changed outside the tool are released, not overwritten.** If a
  managed permission's role changes in Connect, `posit-access` stops managing it instead of
  potentially downgrading someone.
- **The plan is revalidated before applying.** Permissions are re-fetched and the plan is
  recomputed immediately before any change. If Connect changed while you were reviewing, the
  stale plan is not applied; the updated plan is shown instead.
- **Adds and updates run before removals**, so applying a plan cannot create a transient
  access gap.
- **No automatic sync.** Nothing changes in Connect until `Ctrl+U`, a reviewed diff, and
  `Enter`/`y`.
- **Public access requires a typed confirmation.** Changing access to `all` requires typing
  `public`; `logged_in` shows a warning before the normal confirmation.
- **Inactive ACLs are flagged.** Content whose access type is not `acl` is clearly marked;
  permissions on it are stored but do not restrict access until the type changes.
- **Server mismatch guard.** The access file records the server it belongs to. If the
  configured server changes, sync and access-type changes are blocked until the access file
  path is corrected.
- **No emails.** Adding users through the permission API uses `send_email: false`.

## Blast radius

`posit-access` can add, update, and remove content permissions, and can change a content
item's access type. It cannot delete content, users, or groups, and it cannot transfer
ownership.

The size of the blast radius depends almost entirely on the API key:

- An **Administrator** key can manage every content item's ACL and access type. Use it only
  when you actually need server-wide access.
- A **Publisher** key is limited to content it owns or collaborates on.
- A custom role with only `users:read`, `content:read`, `content:update-permissions`, and
  `content:update` is preferable to an Administrator key for day-to-day use. Drop
  `content:update` if you never need to change access type from this tool.

Operational notes:

- The API key is stored in plaintext in `~/.config/posit-access/config.toml` with mode `0600`
  on Unix. Do not commit that file to a dotfiles repository. Use a dedicated key and rotate
  it if it is exposed.
- The access file is local state. Keep it on the machine that runs the tool and keep it
  per-server. It is written atomically with mode `0600`.
- The tool has no cross-process lock. Do not run two instances against the same access file
  and server at the same time.
- Do not edit `access.json` while the TUI is running; the in-memory state will overwrite
  external edits on the next save.
- There is still a small race between the final revalidation and the write request. If
  another administrator changes the same permission in that window, Connect's last write
  wins. Use the live ACL view (`p`) to inspect the result.

## Local state

`~/.config/posit-access/access.json`:

```json
{
  "version": 1,
  "server_url": "https://connect.example.com",
  "groups": [
    { "id": "uuid", "name": "Analysts", "members": ["user-guid"] }
  ],
  "assignments": {
    "content-guid": [
      { "role": "viewer", "principal_type": "group", "group_id": "uuid" },
      { "role": "owner", "principal_type": "user", "user_guid": "user-guid" }
    ]
  },
  "managed_permissions": {
    "content-guid": [
      { "permission_id": "412", "principal_guid": "user-guid", "role": "viewer" }
    ]
  },
  "dirty_apps": ["content-guid"]
}
```

The file is human-readable and safe to edit while the TUI is closed. Keep it with the
server it belongs to.

## Development

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
pre-commit run --all-files
```

### Mock Connect server

`scripts/mock_connect.py` is an in-memory Connect API for development:

```bash
python3 scripts/mock_connect.py --port 8765
```

Configure `posit-access` with:

- Server URL: `http://127.0.0.1:8765`
- API key: `dev`

It seeds eight users, six content items (including archived content and native group
permissions), and supports the permission and access-type endpoints. It deliberately returns
`404` for `/__api__/v1/groups` so the app cannot accidentally depend on native groups.

Inspect the server state:

```bash
curl http://127.0.0.1:8765/debug | python3 -m json.tool
```

### README screenshots

The screenshots in `docs/screenshots/` are captured against the mock server with
`scripts/capture_screenshots.py` (requires `tmux`, `rsvg-convert`, and Fira Code):

```bash
python3 scripts/capture_screenshots.py
```

The script uses a temporary HOME and never reads or writes your real
`~/.config/posit-access/` state.

## Limitations

- Native Posit Connect groups are ignored. Local groups are expanded to individual user
  permissions.
- Users and groups are not created or deleted in Connect.
- User roles, account locking, and passwords are not managed.
- Content ownership transfer is not supported.
- No email notifications are sent.
- Bulk multi-select is not implemented; assignments and memberships are edited one at a time.
- Environment (execution environment) permissions are separate from content permissions and
  are not managed here.

## License

MIT — see [LICENSE](LICENSE).
