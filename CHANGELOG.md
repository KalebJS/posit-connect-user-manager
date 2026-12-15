## 0.3.1 (2026-12-15)

### Fix

- **ui**: truncate long principals in live ACL view

## 0.3.0 (2026-12-15)

### Feat

- **ui**: surface owner and contributor applications

### Fix

- **ui**: allow typing hjkl in picker filters

## 0.2.0 (2026-12-15)

### Feat

- add CLI help and version output
- add posit-access TUI for managing Connect access

### Fix

- harden sync safety around owners and stale plans
- satisfy newer clippy lints

## 0.1.0 (2026-12-15)

### Feat

- local groups of Connect users, independent of native Connect groups
- expand local groups into individual content permissions with viewer, reviewer, and owner roles
- safe staged sync with a reviewable diff and managed-permission ledger
- re-fetch and re-plan immediately before applying; stale plans are never applied
- explicit content-owner protection in the sync planner
- external permissions and the content owner are never modified
- conflict detection for externally changed or lower-role permissions
- live ACL inspection with managed/external markers
- content access-type changes with confirmation warnings
- typed `public` confirmation before anonymous access is enabled
- users, groups, applications, and settings pages with fuzzy filtering
- access file server guard and atomic 0600 config/access writes

### Test

- 124 unit, rendering, HTTP-client, and state-machine tests
- in-memory mock Connect server for end-to-end development
