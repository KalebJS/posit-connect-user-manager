use crate::api::types::Permission;
use crate::store::{role_rank, DesiredPermission, ManagedPermission};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncOpKind {
    Add,
    Update,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncOp {
    pub content_guid: String,
    pub content_label: String,
    pub kind: SyncOpKind,
    pub permission_id: Option<String>,
    pub principal_guid: String,
    pub principal_label: String,
    pub role: String,
    pub old_role: Option<String>,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictKind {
    /// Connect has this user's permission at a lower role than the local
    /// assignment wants, and the permission is not managed by us.
    ExternalRoleLower,
    /// A permission we manage was changed outside the tool.
    ManagedRoleChanged,
    /// A group member GUID is not in the loaded Connect user list.
    MissingUser,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncConflict {
    pub content_guid: String,
    pub content_label: String,
    pub principal_guid: String,
    pub principal_label: String,
    pub kind: ConflictKind,
    pub current_role: Option<String>,
    pub desired_role: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct AppPlan {
    pub content_guid: String,
    pub content_label: String,
    pub access_type: String,
    pub adds: Vec<SyncOp>,
    pub updates: Vec<SyncOp>,
    pub removes: Vec<SyncOp>,
    /// Ledger entries to drop without touching Connect (permission deleted or
    /// changed externally).
    pub releases: Vec<ManagedPermission>,
    pub conflicts: Vec<SyncConflict>,
    pub in_sync: usize,
    pub external_group_permissions: usize,
}

impl AppPlan {
    pub fn op_count(&self) -> usize {
        self.adds.len() + self.updates.len() + self.removes.len()
    }

    pub fn has_changes(&self) -> bool {
        self.op_count() > 0
    }

    pub fn has_conflicts(&self) -> bool {
        !self.conflicts.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncError {
    pub content_guid: String,
    pub content_label: String,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct SyncPlan {
    pub apps: Vec<AppPlan>,
    pub errors: Vec<SyncError>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncTotals {
    pub apps: usize,
    pub apps_with_changes: usize,
    pub adds: usize,
    pub updates: usize,
    pub removes: usize,
    pub conflicts: usize,
    pub errors: usize,
}

impl SyncPlan {
    pub fn totals(&self) -> SyncTotals {
        let mut totals = SyncTotals::default();
        for app in &self.apps {
            totals.apps += 1;
            if app.has_changes() {
                totals.apps_with_changes += 1;
            }
            totals.adds += app.adds.len();
            totals.updates += app.updates.len();
            totals.removes += app.removes.len();
            totals.conflicts += app.conflicts.len();
        }
        totals.errors = self.errors.len();
        totals
    }

    pub fn has_changes(&self) -> bool {
        self.apps.iter().any(|a| a.has_changes())
    }

    pub fn has_conflicts(&self) -> bool {
        self.apps.iter().any(|a| a.has_conflicts())
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        !self.has_changes() && !self.has_conflicts() && !self.has_errors()
    }
}

#[derive(Debug, Clone)]
pub struct PlanInput {
    pub content_guid: String,
    pub content_label: String,
    pub access_type: String,
    /// The Connect content owner. This principal is never updated or removed,
    /// even if an old ledger entry exists for it.
    pub owner_guid: Option<String>,
    pub desired: BTreeMap<String, DesiredPermission>,
    pub managed: Vec<ManagedPermission>,
    /// `Some` only when the Connect user list is loaded. Missing GUIDs are then
    /// treated as stale group members rather than silently granted.
    pub known_users: Option<HashMap<String, String>>,
    /// GUID -> display label for operation/conflict rows.
    pub user_labels: HashMap<String, String>,
}

impl PlanInput {
    fn label(&self, guid: &str) -> String {
        self.user_labels
            .get(guid)
            .cloned()
            .unwrap_or_else(|| guid.to_string())
    }
}

/// Compute the changes required to make Connect match local assignments.
///
/// Only permissions recorded in `managed` are ever updated or removed. External
/// permissions are left alone; when they grant a lower role than desired they
/// become conflicts instead.
pub fn plan_app(input: &PlanInput, current: &[Permission]) -> AppPlan {
    let mut plan = AppPlan {
        content_guid: input.content_guid.clone(),
        content_label: input.content_label.clone(),
        access_type: input.access_type.clone(),
        ..AppPlan::default()
    };

    let mut current_by_user: HashMap<&str, &Permission> = HashMap::new();
    for permission in current {
        if permission.principal_type == "group" {
            plan.external_group_permissions += 1;
        } else {
            current_by_user.insert(permission.principal_guid.as_str(), permission);
        }
    }

    let managed_by_principal: HashMap<&str, &ManagedPermission> = input
        .managed
        .iter()
        .map(|m| (m.principal_guid.as_str(), m))
        .collect();

    let owner_guid = input.owner_guid.as_deref();
    let mut handled_managed: HashSet<String> = HashSet::new();

    for (guid, desired) in &input.desired {
        let label = input.label(guid);

        // The content owner has access by virtue of ownership. Never add,
        // update, or remove a permission for them. If an old ledger entry
        // exists, release it instead of touching the owner's ACL entry.
        if owner_guid == Some(guid.as_str()) {
            if let Some(managed) = managed_by_principal.get(guid.as_str()).copied() {
                handled_managed.insert(managed.permission_id.clone());
                plan.releases.push(managed.clone());
            }
            plan.in_sync += 1;
            continue;
        }

        if let Some(known) = &input.known_users {
            if !known.contains_key(guid) {
                plan.conflicts.push(SyncConflict {
                    content_guid: input.content_guid.clone(),
                    content_label: input.content_label.clone(),
                    principal_guid: guid.clone(),
                    principal_label: label,
                    kind: ConflictKind::MissingUser,
                    current_role: None,
                    desired_role: Some(desired.role.clone()),
                });
                continue;
            }
        }

        let managed = managed_by_principal.get(guid.as_str()).copied();
        let current_permission = current_by_user.get(guid.as_str()).copied();

        // This principal is part of the desired state, so the removal pass must
        // not reinterpret its ledger entry.
        if let Some(managed) = managed {
            handled_managed.insert(managed.permission_id.clone());
        }

        match current_permission {
            Some(current_permission) => {
                let managed_matches_current = managed
                    .zip(current_permission.id.as_deref())
                    .map(|(m, id)| m.permission_id == id)
                    .unwrap_or(false);

                if managed_matches_current {
                    let managed = managed.expect("checked above");
                    handled_managed.insert(managed.permission_id.clone());

                    if current_permission.role == managed.role {
                        // The permission is exactly what we last wrote.
                        if current_permission.role == desired.role {
                            plan.in_sync += 1;
                        } else {
                            plan.updates.push(SyncOp {
                                content_guid: input.content_guid.clone(),
                                content_label: input.content_label.clone(),
                                kind: SyncOpKind::Update,
                                permission_id: current_permission.id.clone(),
                                principal_guid: guid.clone(),
                                principal_label: label,
                                role: desired.role.clone(),
                                old_role: Some(current_permission.role.clone()),
                                sources: desired.sources.clone(),
                            });
                        }
                    } else if role_rank(&current_permission.role) >= role_rank(&desired.role) {
                        // Someone changed it outside the tool, but the user
                        // already has at least the desired access. Stop
                        // managing it instead of downgrading them.
                        plan.releases.push(managed.clone());
                        plan.in_sync += 1;
                    } else {
                        plan.conflicts.push(SyncConflict {
                            content_guid: input.content_guid.clone(),
                            content_label: input.content_label.clone(),
                            principal_guid: guid.clone(),
                            principal_label: label,
                            kind: ConflictKind::ManagedRoleChanged,
                            current_role: Some(current_permission.role.clone()),
                            desired_role: Some(desired.role.clone()),
                        });
                    }
                } else {
                    // External permission (or a managed entry whose permission
                    // ID was replaced). Never modify it.
                    if let Some(managed) = managed {
                        plan.releases.push(managed.clone());
                    }
                    if role_rank(&current_permission.role) >= role_rank(&desired.role) {
                        plan.in_sync += 1;
                    } else {
                        plan.conflicts.push(SyncConflict {
                            content_guid: input.content_guid.clone(),
                            content_label: input.content_label.clone(),
                            principal_guid: guid.clone(),
                            principal_label: label,
                            kind: ConflictKind::ExternalRoleLower,
                            current_role: Some(current_permission.role.clone()),
                            desired_role: Some(desired.role.clone()),
                        });
                    }
                }
            }
            None => {
                // No current permission. If we had a ledger entry, the
                // permission was deleted externally; re-add it and replace the
                // ledger entry on success.
                if let Some(managed) = managed {
                    handled_managed.insert(managed.permission_id.clone());
                }
                plan.adds.push(SyncOp {
                    content_guid: input.content_guid.clone(),
                    content_label: input.content_label.clone(),
                    kind: SyncOpKind::Add,
                    permission_id: None,
                    principal_guid: guid.clone(),
                    principal_label: label,
                    role: desired.role.clone(),
                    old_role: None,
                    sources: desired.sources.clone(),
                });
            }
        }
    }

    // Managed permissions that are no longer desired.
    for managed in &input.managed {
        if handled_managed.contains(&managed.permission_id) {
            continue;
        }

        // Never remove the content owner's ACL entry, even if an old ledger
        // entry claims it.
        if owner_guid == Some(managed.principal_guid.as_str()) {
            plan.releases.push(managed.clone());
            continue;
        }

        let current_permission = current_by_user
            .get(managed.principal_guid.as_str())
            .copied();
        let same_entry = current_permission
            .map(|p| {
                p.id.as_deref() == Some(managed.permission_id.as_str()) && p.role == managed.role
            })
            .unwrap_or(false);

        if same_entry {
            let current = current_permission.expect("same_entry implies present");
            plan.removes.push(SyncOp {
                content_guid: input.content_guid.clone(),
                content_label: input.content_label.clone(),
                kind: SyncOpKind::Remove,
                permission_id: Some(managed.permission_id.clone()),
                principal_guid: managed.principal_guid.clone(),
                principal_label: input.label(&managed.principal_guid),
                role: managed.role.clone(),
                old_role: Some(current.role.clone()),
                sources: Vec::new(),
            });
        } else {
            // Permission disappeared, was recreated, or changed outside the
            // tool. Drop our claim rather than deleting something we no longer
            // recognize.
            plan.releases.push(managed.clone());
        }
    }

    plan.adds.sort_by(|a, b| {
        a.principal_label
            .to_lowercase()
            .cmp(&b.principal_label.to_lowercase())
    });
    plan.updates.sort_by(|a, b| {
        a.principal_label
            .to_lowercase()
            .cmp(&b.principal_label.to_lowercase())
    });
    plan.removes.sort_by(|a, b| {
        a.principal_label
            .to_lowercase()
            .cmp(&b.principal_label.to_lowercase())
    });
    plan.conflicts.sort_by(|a, b| {
        a.principal_label
            .to_lowercase()
            .cmp(&b.principal_label.to_lowercase())
            .then_with(|| a.content_label.cmp(&b.content_label))
    });

    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::DesiredPermission;

    fn desired(guid: &str, role: &str) -> BTreeMap<String, DesiredPermission> {
        let mut map = BTreeMap::new();
        map.insert(
            guid.to_string(),
            DesiredPermission {
                user_guid: guid.to_string(),
                role: role.to_string(),
                sources: vec!["Direct".to_string()],
            },
        );
        map
    }

    fn input(desired: BTreeMap<String, DesiredPermission>) -> PlanInput {
        PlanInput {
            content_guid: "c1".into(),
            content_label: "Sales Dashboard".into(),
            access_type: "acl".into(),
            owner_guid: None,
            desired,
            managed: Vec::new(),
            known_users: None,
            user_labels: HashMap::from([
                ("u1".to_string(), "@alice (Alice)".to_string()),
                ("u2".to_string(), "@bob (Bob)".to_string()),
            ]),
        }
    }

    fn permission(id: &str, guid: &str, role: &str) -> Permission {
        Permission {
            id: Some(id.into()),
            content_guid: Some("c1".into()),
            principal_guid: guid.into(),
            principal_type: "user".into(),
            role: role.into(),
        }
    }

    fn managed(id: &str, guid: &str, role: &str) -> ManagedPermission {
        ManagedPermission {
            permission_id: id.into(),
            principal_guid: guid.into(),
            role: role.into(),
        }
    }

    #[test]
    fn adds_when_no_current_permission() {
        let plan = plan_app(&input(desired("u1", "viewer")), &[]);
        assert_eq!(plan.adds.len(), 1);
        assert_eq!(plan.adds[0].principal_guid, "u1");
        assert_eq!(plan.adds[0].role, "viewer");
        assert!(plan.updates.is_empty());
        assert!(plan.removes.is_empty());
        assert!(plan.conflicts.is_empty());
    }

    #[test]
    fn in_sync_when_external_permission_has_same_role() {
        let plan = plan_app(
            &input(desired("u1", "viewer")),
            &[permission("1", "u1", "viewer")],
        );
        assert!(plan.adds.is_empty());
        assert!(plan.updates.is_empty());
        assert!(plan.removes.is_empty());
        assert!(plan.conflicts.is_empty());
        assert_eq!(plan.in_sync, 1);
    }

    #[test]
    fn updates_managed_permission_when_role_changes() {
        let mut input = input(desired("u1", "owner"));
        input.managed = vec![managed("1", "u1", "viewer")];
        let plan = plan_app(&input, &[permission("1", "u1", "viewer")]);
        assert_eq!(plan.updates.len(), 1);
        assert_eq!(plan.updates[0].permission_id.as_deref(), Some("1"));
        assert_eq!(plan.updates[0].old_role.as_deref(), Some("viewer"));
        assert_eq!(plan.updates[0].role, "owner");
        assert!(plan.adds.is_empty());
        assert!(plan.removes.is_empty());
    }

    #[test]
    fn external_lower_role_is_a_conflict_not_an_update() {
        let plan = plan_app(
            &input(desired("u1", "owner")),
            &[permission("1", "u1", "viewer")],
        );
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].kind, ConflictKind::ExternalRoleLower);
        assert_eq!(plan.conflicts[0].current_role.as_deref(), Some("viewer"));
        assert_eq!(plan.conflicts[0].desired_role.as_deref(), Some("owner"));
        assert!(plan.updates.is_empty());
        assert!(plan.adds.is_empty());
    }

    #[test]
    fn external_higher_role_satisfies_desired_role() {
        let plan = plan_app(
            &input(desired("u1", "viewer")),
            &[permission("1", "u1", "owner")],
        );
        assert!(plan.conflicts.is_empty());
        assert!(plan.updates.is_empty());
        assert_eq!(plan.in_sync, 1);
    }

    #[test]
    fn removes_managed_permission_no_longer_desired() {
        let mut input = input(BTreeMap::new());
        input.managed = vec![managed("1", "u1", "viewer")];
        let plan = plan_app(&input, &[permission("1", "u1", "viewer")]);
        assert_eq!(plan.removes.len(), 1);
        assert_eq!(plan.removes[0].permission_id.as_deref(), Some("1"));
        assert_eq!(plan.removes[0].principal_guid, "u1");
    }

    #[test]
    fn never_removes_external_permission() {
        let input = input(BTreeMap::new());
        let plan = plan_app(&input, &[permission("1", "u1", "viewer")]);
        assert!(plan.removes.is_empty());
        assert!(plan.releases.is_empty());
        assert_eq!(plan.in_sync, 0);
    }

    #[test]
    fn releases_managed_permission_changed_externally() {
        let mut input = input(desired("u1", "viewer"));
        input.managed = vec![managed("1", "u1", "viewer")];
        let plan = plan_app(&input, &[permission("1", "u1", "owner")]);
        assert!(plan.updates.is_empty());
        assert!(plan.conflicts.is_empty());
        assert_eq!(plan.releases.len(), 1);
        assert_eq!(plan.in_sync, 1);
    }

    #[test]
    fn managed_role_lowered_externally_is_a_conflict() {
        let mut input = input(desired("u1", "owner"));
        input.managed = vec![managed("1", "u1", "owner")];
        let plan = plan_app(&input, &[permission("1", "u1", "viewer")]);
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].kind, ConflictKind::ManagedRoleChanged);
        assert!(plan.updates.is_empty());
    }

    #[test]
    fn recreates_managed_permission_deleted_externally() {
        let mut input = input(desired("u1", "viewer"));
        input.managed = vec![managed("1", "u1", "viewer")];
        let plan = plan_app(&input, &[]);
        assert_eq!(plan.adds.len(), 1);
        assert!(plan.releases.is_empty());
    }

    #[test]
    fn releases_managed_permission_deleted_and_no_longer_desired() {
        let mut input = input(BTreeMap::new());
        input.managed = vec![managed("1", "u1", "viewer")];
        let plan = plan_app(&input, &[]);
        assert!(plan.removes.is_empty());
        assert_eq!(plan.releases.len(), 1);
    }

    #[test]
    fn managed_permission_id_mismatch_releases_old_entry() {
        let mut input = input(desired("u1", "viewer"));
        input.managed = vec![managed("old-id", "u1", "viewer")];
        let plan = plan_app(&input, &[permission("new-id", "u1", "viewer")]);
        assert!(plan.adds.is_empty());
        assert!(plan.updates.is_empty());
        assert_eq!(plan.releases.len(), 1);
        assert_eq!(plan.releases[0].permission_id, "old-id");
        assert_eq!(plan.in_sync, 1);
    }

    #[test]
    fn missing_user_is_a_conflict_when_user_list_is_loaded() {
        let mut input = input(desired("missing", "viewer"));
        input.known_users = Some(HashMap::from([("u1".to_string(), "u1".to_string())]));
        let plan = plan_app(&input, &[]);
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].kind, ConflictKind::MissingUser);
        assert!(plan.adds.is_empty());
    }

    #[test]
    fn unknown_user_is_granted_when_user_list_is_not_loaded() {
        let plan = plan_app(&input(desired("missing", "viewer")), &[]);
        assert_eq!(plan.adds.len(), 1);
        assert!(plan.conflicts.is_empty());
    }

    #[test]
    fn group_permissions_are_counted_and_ignored() {
        let mut group_permission = permission("1", "g1", "viewer");
        group_permission.principal_type = "group".into();
        let plan = plan_app(&input(desired("u1", "viewer")), &[group_permission]);
        assert_eq!(plan.external_group_permissions, 1);
        assert_eq!(plan.adds.len(), 1);
    }

    #[test]
    fn totals_count_operations_and_errors() {
        let mut plan = SyncPlan::default();
        plan.apps
            .push(plan_app(&input(desired("u1", "viewer")), &[]));
        let mut second = input(BTreeMap::new());
        second.content_guid = "c2".into();
        second.content_label = "Second".into();
        second.managed = vec![managed("9", "u2", "viewer")];
        plan.apps
            .push(plan_app(&second, &[permission("9", "u2", "viewer")]));
        plan.errors.push(SyncError {
            content_guid: "c3".into(),
            content_label: "Broken".into(),
            message: "boom".into(),
        });

        let totals = plan.totals();
        assert_eq!(totals.apps, 2);
        assert_eq!(totals.apps_with_changes, 2);
        assert_eq!(totals.adds, 1);
        assert_eq!(totals.removes, 1);
        assert_eq!(totals.errors, 1);
        assert!(!plan.is_empty());
    }

    #[test]
    fn access_type_is_carried_into_plan() {
        let mut input = input(desired("u1", "viewer"));
        input.access_type = "all".into();
        let plan = plan_app(&input, &[]);
        assert_eq!(plan.access_type, "all");
    }

    #[test]
    fn external_owner_permission_is_never_removed() {
        let input = input(BTreeMap::new());
        let plan = plan_app(&input, &[permission("owner-1", "owner-guid", "owner")]);
        assert!(plan.removes.is_empty());
        assert!(plan.releases.is_empty());
    }

    #[test]
    fn content_owner_desired_never_gets_a_managed_permission() {
        let mut input = input(desired("owner-guid", "viewer"));
        input.owner_guid = Some("owner-guid".into());
        input.managed = vec![managed("1", "owner-guid", "owner")];
        let plan = plan_app(&input, &[permission("1", "owner-guid", "owner")]);
        assert!(plan.adds.is_empty());
        assert!(plan.updates.is_empty());
        assert!(plan.removes.is_empty());
        assert_eq!(plan.releases.len(), 1);
        assert_eq!(plan.in_sync, 1);
    }

    #[test]
    fn content_owner_ledger_entry_is_released_not_deleted() {
        let mut input = input(BTreeMap::new());
        input.owner_guid = Some("owner-guid".into());
        input.managed = vec![managed("1", "owner-guid", "owner")];
        let plan = plan_app(&input, &[permission("1", "owner-guid", "owner")]);
        assert!(plan.removes.is_empty());
        assert_eq!(plan.releases.len(), 1);
        assert_eq!(plan.releases[0].permission_id, "1");
    }

    #[test]
    fn owner_guid_does_not_protect_other_collaborators() {
        let mut input = input(BTreeMap::new());
        input.owner_guid = Some("owner-guid".into());
        input.managed = vec![managed("1", "collaborator-guid", "owner")];
        let plan = plan_app(&input, &[permission("1", "collaborator-guid", "owner")]);
        assert_eq!(plan.removes.len(), 1);
    }
}
