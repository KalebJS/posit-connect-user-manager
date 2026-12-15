## 0.1.0 (2026-12-15)

### Feat

- local groups of Connect users, independent of native Connect groups
- expand local groups into individual content permissions with viewer, reviewer, and owner roles
- safe staged sync with a reviewable diff and managed-permission ledger
- external permissions and the content owner are never modified
- conflict detection for externally changed or lower-role permissions
- live ACL inspection with managed/external markers
- content access-type changes with confirmation warnings
- users, groups, applications, and settings pages with fuzzy filtering
- access file server guard and atomic 0600 config/access writes

### Test

- 118 unit, rendering, HTTP-client, and state-machine tests
- in-memory mock Connect server for end-to-end development
