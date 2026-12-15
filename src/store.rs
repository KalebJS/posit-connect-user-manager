use crate::config::default_access_path;
use crate::error::AppError;
use crate::util::{expand_tilde, write_private};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const STORE_VERSION: u32 = 1;
pub const ROLE_OPTIONS: [&str; 3] = ["viewer", "reviewer", "owner"];

/// The highest content role wins when a user is covered by several sources.
pub fn role_rank(role: &str) -> u8 {
    match role.to_ascii_lowercase().as_str() {
        "owner" | "author" | "publisher" => 3,
        "reviewer" => 2,
        "viewer" => 1,
        _ => 0,
    }
}

pub fn better_role<'a>(a: &'a str, b: &'a str) -> &'a str {
    if role_rank(a) >= role_rank(b) {
        a
    } else {
        b
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalGroup {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "principal_type", rename_all = "lowercase")]
pub enum Principal {
    User { user_guid: String },
    Group { group_id: String },
}

impl Principal {
    pub fn user(user_guid: impl Into<String>) -> Self {
        Self::User {
            user_guid: user_guid.into(),
        }
    }

    pub fn group(group_id: impl Into<String>) -> Self {
        Self::Group {
            group_id: group_id.into(),
        }
    }

    pub fn group_id(&self) -> Option<&str> {
        match self {
            Self::Group { group_id } => Some(group_id),
            Self::User { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Assignment {
    pub role: String,
    #[serde(flatten)]
    pub principal: Principal,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManagedPermission {
    pub permission_id: String,
    pub principal_guid: String,
    pub role: String,
}

/// A permission the tool wants a user to have on a content item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesiredPermission {
    pub user_guid: String,
    pub role: String,
    /// "Direct" and/or "#Group Name" entries, for display and the sync diff.
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LocalStore {
    #[serde(default = "default_version")]
    pub version: u32,
    /// Which Connect server this store belongs to. Prevents mixing GUIDs
    /// between servers.
    #[serde(default)]
    pub server_url: String,
    #[serde(default)]
    pub groups: Vec<LocalGroup>,
    #[serde(default)]
    pub assignments: BTreeMap<String, Vec<Assignment>>,
    #[serde(default)]
    pub managed_permissions: BTreeMap<String, Vec<ManagedPermission>>,
    /// Content GUIDs with local changes not yet applied to Connect.
    #[serde(default)]
    pub dirty_apps: BTreeSet<String>,
}

fn default_version() -> u32 {
    STORE_VERSION
}

impl Default for LocalStore {
    fn default() -> Self {
        Self {
            version: STORE_VERSION,
            server_url: String::new(),
            groups: Vec::new(),
            assignments: BTreeMap::new(),
            managed_permissions: BTreeMap::new(),
            dirty_apps: BTreeSet::new(),
        }
    }
}

impl LocalStore {
    pub fn default_path() -> PathBuf {
        expand_tilde(&default_access_path())
    }

    pub fn load(path: &Path) -> Result<Self, AppError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let contents = std::fs::read_to_string(path).map_err(AppError::Io)?;
        let store: Self = serde_json::from_str(&contents)?;
        if store.version > STORE_VERSION {
            return Err(AppError::Api(format!(
                "Access file version {} is newer than this build supports ({})",
                store.version, STORE_VERSION
            )));
        }
        Ok(store)
    }

    pub fn save(&mut self, path: &Path) -> Result<(), AppError> {
        self.version = STORE_VERSION;
        self.groups.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        for group in &mut self.groups {
            group.members.sort();
            group.members.dedup();
        }
        let contents = serde_json::to_string_pretty(self)?;
        write_private(path, &contents).map_err(AppError::Io)?;
        Ok(())
    }

    // -----------------------------------------------------------------
    // Groups
    // -----------------------------------------------------------------

    pub fn group(&self, id: &str) -> Option<&LocalGroup> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn group_mut(&mut self, id: &str) -> Option<&mut LocalGroup> {
        self.groups.iter_mut().find(|g| g.id == id)
    }

    pub fn group_by_name(&self, name: &str) -> Option<&LocalGroup> {
        let needle = name.trim().to_lowercase();
        self.groups
            .iter()
            .find(|g| g.name.trim().to_lowercase() == needle)
    }

    pub fn group_name(&self, id: &str) -> String {
        self.group(id)
            .map(|g| g.name.clone())
            .unwrap_or_else(|| format!("(missing group {id})"))
    }

    pub fn create_group(&mut self, name: &str) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Group name cannot be empty".into());
        }
        if self.group_by_name(name).is_some() {
            return Err(format!("A group named \"{name}\" already exists"));
        }
        let id = uuid::Uuid::new_v4().to_string();
        self.groups.push(LocalGroup {
            id: id.clone(),
            name: name.to_string(),
            members: Vec::new(),
        });
        Ok(id)
    }

    pub fn rename_group(&mut self, id: &str, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Group name cannot be empty".into());
        }
        if let Some(existing) = self.group_by_name(name) {
            if existing.id != id {
                return Err(format!("A group named \"{name}\" already exists"));
            }
        }
        let group = self
            .group_mut(id)
            .ok_or_else(|| "Group no longer exists".to_string())?;
        group.name = name.to_string();
        Ok(())
    }

    /// Delete a group and its assignments. Returns the content GUIDs that
    /// became dirty.
    pub fn delete_group(&mut self, id: &str) -> Vec<String> {
        self.groups.retain(|g| g.id != id);

        let mut affected = Vec::new();
        for (content_guid, assignments) in &mut self.assignments {
            let before = assignments.len();
            assignments.retain(|a| a.principal.group_id() != Some(id));
            if assignments.len() != before {
                affected.push(content_guid.clone());
            }
        }
        self.assignments.retain(|_, a| !a.is_empty());
        for guid in &affected {
            self.dirty_apps.insert(guid.clone());
        }
        affected
    }

    pub fn add_member(&mut self, group_id: &str, user_guid: &str) -> bool {
        let Some(group) = self.group_mut(group_id) else {
            return false;
        };
        if group.members.iter().any(|m| m == user_guid) {
            return false;
        }
        group.members.push(user_guid.to_string());
        group.members.sort();
        group.members.dedup();
        true
    }

    pub fn remove_member(&mut self, group_id: &str, user_guid: &str) -> bool {
        let Some(group) = self.group_mut(group_id) else {
            return false;
        };
        let before = group.members.len();
        group.members.retain(|m| m != user_guid);
        group.members.len() != before
    }

    pub fn groups_for_user(&self, user_guid: &str) -> Vec<&LocalGroup> {
        let mut groups: Vec<&LocalGroup> = self
            .groups
            .iter()
            .filter(|g| g.members.iter().any(|m| m == user_guid))
            .collect();
        groups.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        groups
    }

    pub fn members_for_group(&self, group_id: &str) -> &[String] {
        self.group(group_id)
            .map(|g| g.members.as_slice())
            .unwrap_or(&[])
    }

    // -----------------------------------------------------------------
    // Assignments
    // -----------------------------------------------------------------

    pub fn assignments_for(&self, content_guid: &str) -> &[Assignment] {
        self.assignments
            .get(content_guid)
            .map(|a| a.as_slice())
            .unwrap_or(&[])
    }

    pub fn find_assignment(
        &self,
        content_guid: &str,
        principal: &Principal,
    ) -> Option<&Assignment> {
        self.assignments_for(content_guid)
            .iter()
            .find(|a| &a.principal == principal)
    }

    /// Add or update an assignment. Returns true when the store changed.
    pub fn upsert_assignment(
        &mut self,
        content_guid: &str,
        principal: Principal,
        role: &str,
    ) -> bool {
        let entry = self
            .assignments
            .entry(content_guid.to_string())
            .or_default();
        if let Some(existing) = entry.iter_mut().find(|a| a.principal == principal) {
            if existing.role == role {
                return false;
            }
            existing.role = role.to_string();
        } else {
            entry.push(Assignment {
                role: role.to_string(),
                principal,
            });
        }
        self.dirty_apps.insert(content_guid.to_string());
        true
    }

    pub fn remove_assignment(&mut self, content_guid: &str, principal: &Principal) -> bool {
        let Some(entry) = self.assignments.get_mut(content_guid) else {
            return false;
        };
        let before = entry.len();
        entry.retain(|a| &a.principal != principal);
        let changed = entry.len() != before;
        if entry.is_empty() {
            self.assignments.remove(content_guid);
        }
        if changed {
            self.dirty_apps.insert(content_guid.to_string());
        }
        changed
    }

    pub fn assignment_role(&self, content_guid: &str, principal: &Principal) -> Option<&str> {
        self.find_assignment(content_guid, principal)
            .map(|a| a.role.as_str())
    }

    pub fn all_assigned_content(&self) -> Vec<String> {
        self.assignments
            .iter()
            .filter(|(_, a)| !a.is_empty())
            .map(|(guid, _)| guid.clone())
            .collect()
    }

    pub fn apps_with_group(&self, group_id: &str) -> Vec<String> {
        self.assignments
            .iter()
            .filter(|(_, assignments)| {
                assignments
                    .iter()
                    .any(|a| a.principal.group_id() == Some(group_id))
            })
            .map(|(guid, _)| guid.clone())
            .collect()
    }

    /// Expand direct assignments and local groups into one desired permission
    /// per user, taking the highest role from any source.
    pub fn desired_permissions(&self, content_guid: &str) -> BTreeMap<String, DesiredPermission> {
        let mut desired: BTreeMap<String, DesiredPermission> = BTreeMap::new();

        for assignment in self.assignments_for(content_guid) {
            match &assignment.principal {
                Principal::User { user_guid } => {
                    merge_desired(
                        &mut desired,
                        user_guid,
                        &assignment.role,
                        "Direct".to_string(),
                    );
                }
                Principal::Group { group_id } => {
                    if let Some(group) = self.group(group_id) {
                        let source = format!("#{}", group.name);
                        for member in &group.members {
                            merge_desired(&mut desired, member, &assignment.role, source.clone());
                        }
                    }
                }
            }
        }

        // Keep "Direct" first, then group sources alphabetically.
        for permission in desired.values_mut() {
            permission.sources.sort_by(|a, b| {
                let rank = |s: &str| usize::from(s != "Direct");
                rank(a)
                    .cmp(&rank(b))
                    .then_with(|| a.to_lowercase().cmp(&b.to_lowercase()))
            });
        }

        desired
    }

    // -----------------------------------------------------------------
    // Dirty tracking
    // -----------------------------------------------------------------

    pub fn mark_dirty(&mut self, content_guid: &str) {
        if !content_guid.is_empty() {
            self.dirty_apps.insert(content_guid.to_string());
        }
    }

    pub fn mark_dirty_for_group(&mut self, group_id: &str) -> usize {
        let apps = self.apps_with_group(group_id);
        for guid in &apps {
            self.dirty_apps.insert(guid.clone());
        }
        apps.len()
    }

    pub fn clear_dirty(&mut self, content_guid: &str) {
        self.dirty_apps.remove(content_guid);
    }

    pub fn is_dirty(&self, content_guid: &str) -> bool {
        self.dirty_apps.contains(content_guid)
    }

    pub fn dirty_count(&self) -> usize {
        self.dirty_apps.len()
    }

    // -----------------------------------------------------------------
    // Managed permission ledger
    // -----------------------------------------------------------------

    pub fn managed_for(&self, content_guid: &str) -> &[ManagedPermission] {
        self.managed_permissions
            .get(content_guid)
            .map(|m| m.as_slice())
            .unwrap_or(&[])
    }

    /// Record a permission we created or updated. Replaces any existing entry
    /// for the same permission ID or principal.
    pub fn set_managed(&mut self, content_guid: &str, permission: ManagedPermission) {
        let entry = self
            .managed_permissions
            .entry(content_guid.to_string())
            .or_default();
        entry.retain(|m| {
            m.permission_id != permission.permission_id
                && m.principal_guid != permission.principal_guid
        });
        entry.push(permission);
    }

    pub fn remove_managed_by_id(&mut self, content_guid: &str, permission_id: &str) {
        if let Some(entry) = self.managed_permissions.get_mut(content_guid) {
            entry.retain(|m| m.permission_id != permission_id);
            if entry.is_empty() {
                self.managed_permissions.remove(content_guid);
            }
        }
    }
}

fn merge_desired(
    desired: &mut BTreeMap<String, DesiredPermission>,
    user_guid: &str,
    role: &str,
    source: String,
) {
    match desired.get_mut(user_guid) {
        Some(existing) => {
            existing.role = better_role(&existing.role, role).to_string();
            if !existing.sources.iter().any(|s| s == &source) {
                existing.sources.push(source);
            }
        }
        None => {
            desired.insert(
                user_guid.to_string(),
                DesiredPermission {
                    user_guid: user_guid.to_string(),
                    role: role.to_string(),
                    sources: vec![source],
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> LocalStore {
        LocalStore::default()
    }

    #[test]
    fn role_rank_orders_content_roles() {
        assert!(role_rank("owner") > role_rank("reviewer"));
        assert!(role_rank("reviewer") > role_rank("viewer"));
        assert!(role_rank("viewer") > role_rank("unknown"));
        assert_eq!(role_rank("author"), role_rank("owner"));
    }

    #[test]
    fn create_group_rejects_empty_and_duplicate_names() {
        let mut s = store();
        assert!(s.create_group("  ").is_err());
        s.create_group("Analysts").unwrap();
        let err = s.create_group("analysts").unwrap_err();
        assert!(err.contains("already exists"));
    }

    #[test]
    fn create_rename_and_delete_group() {
        let mut s = store();
        let id = s.create_group("Analysts").unwrap();
        s.rename_group(&id, "Data Science").unwrap();
        assert_eq!(s.group(&id).unwrap().name, "Data Science");
        assert!(s.rename_group(&id, "  ").is_err());
        s.delete_group(&id);
        assert!(s.group(&id).is_none());
    }

    #[test]
    fn rename_group_rejects_other_groups_name() {
        let mut s = store();
        let a = s.create_group("A").unwrap();
        s.create_group("B").unwrap();
        assert!(s.rename_group(&a, "B").is_err());
        s.rename_group(&a, "A2").unwrap();
    }

    #[test]
    fn add_and_remove_members_dedups() {
        let mut s = store();
        let id = s.create_group("G").unwrap();
        assert!(s.add_member(&id, "u1"));
        assert!(!s.add_member(&id, "u1"));
        assert!(s.add_member(&id, "u2"));
        assert_eq!(
            s.members_for_group(&id),
            &["u1".to_string(), "u2".to_string()]
        );
        assert!(s.remove_member(&id, "u1"));
        assert!(!s.remove_member(&id, "u1"));
        assert_eq!(s.members_for_group(&id), &["u2".to_string()]);
    }

    #[test]
    fn groups_for_user_is_sorted() {
        let mut s = store();
        let b = s.create_group("Beta").unwrap();
        let a = s.create_group("Alpha").unwrap();
        s.add_member(&b, "u1");
        s.add_member(&a, "u1");
        let names: Vec<_> = s
            .groups_for_user("u1")
            .iter()
            .map(|g| g.name.clone())
            .collect();
        assert_eq!(names, vec!["Alpha", "Beta"]);
    }

    #[test]
    fn deleting_group_removes_assignments_and_marks_dirty() {
        let mut s = store();
        let group = s.create_group("Analysts").unwrap();
        s.upsert_assignment("c1", Principal::group(&group), "viewer");
        s.clear_dirty("c1");
        let affected = s.delete_group(&group);
        assert_eq!(affected, vec!["c1"]);
        assert!(s.assignments_for("c1").is_empty());
        assert!(s.is_dirty("c1"));
    }

    #[test]
    fn upsert_assignment_adds_updates_and_marks_dirty() {
        let mut s = store();
        assert!(s.upsert_assignment("c1", Principal::user("u1"), "viewer"));
        assert!(s.is_dirty("c1"));
        s.clear_dirty("c1");
        assert!(!s.upsert_assignment("c1", Principal::user("u1"), "viewer"));
        assert!(!s.is_dirty("c1"));
        assert!(s.upsert_assignment("c1", Principal::user("u1"), "owner"));
        assert_eq!(
            s.assignment_role("c1", &Principal::user("u1")),
            Some("owner")
        );
    }

    #[test]
    fn remove_assignment_clears_empty_entry() {
        let mut s = store();
        s.upsert_assignment("c1", Principal::user("u1"), "viewer");
        assert!(s.remove_assignment("c1", &Principal::user("u1")));
        assert!(s.assignments_for("c1").is_empty());
        assert!(!s.assignments.contains_key("c1"));
    }

    #[test]
    fn apps_with_group_only_returns_matching_content() {
        let mut s = store();
        let g = s.create_group("G").unwrap();
        s.upsert_assignment("c1", Principal::group(&g), "viewer");
        s.upsert_assignment("c2", Principal::user("u1"), "viewer");
        assert_eq!(s.apps_with_group(&g), vec!["c1"]);
    }

    #[test]
    fn desired_permissions_merges_direct_and_group_roles() {
        let mut s = store();
        let g = s.create_group("Analysts").unwrap();
        s.add_member(&g, "u1");
        s.add_member(&g, "u2");
        s.upsert_assignment("c1", Principal::group(&g), "reviewer");
        s.upsert_assignment("c1", Principal::user("u1"), "owner");

        let desired = s.desired_permissions("c1");
        assert_eq!(desired["u1"].role, "owner");
        assert_eq!(desired["u2"].role, "reviewer");
        assert_eq!(desired["u1"].sources, vec!["Direct", "#Analysts"]);
        assert_eq!(desired["u2"].sources, vec!["#Analysts"]);
    }

    #[test]
    fn desired_permissions_skips_missing_groups() {
        let mut s = store();
        s.upsert_assignment("c1", Principal::group("missing"), "viewer");
        assert!(s.desired_permissions("c1").is_empty());
    }

    #[test]
    fn managed_ledger_replaces_same_principal() {
        let mut s = store();
        s.set_managed(
            "c1",
            ManagedPermission {
                permission_id: "1".into(),
                principal_guid: "u1".into(),
                role: "viewer".into(),
            },
        );
        s.set_managed(
            "c1",
            ManagedPermission {
                permission_id: "2".into(),
                principal_guid: "u1".into(),
                role: "owner".into(),
            },
        );
        assert_eq!(s.managed_for("c1").len(), 1);
        assert_eq!(s.managed_for("c1")[0].permission_id, "2");
    }

    #[test]
    fn managed_ledger_updates_and_removes() {
        let mut s = store();
        s.set_managed(
            "c1",
            ManagedPermission {
                permission_id: "1".into(),
                principal_guid: "u1".into(),
                role: "viewer".into(),
            },
        );
        s.set_managed(
            "c1",
            ManagedPermission {
                permission_id: "1".into(),
                principal_guid: "u1".into(),
                role: "owner".into(),
            },
        );
        assert_eq!(s.managed_for("c1")[0].role, "owner");
        s.remove_managed_by_id("c1", "1");
        assert!(s.managed_for("c1").is_empty());
    }

    #[test]
    fn dirty_tracking_is_deduped() {
        let mut s = store();
        s.mark_dirty("c1");
        s.mark_dirty("c1");
        assert_eq!(s.dirty_count(), 1);
        s.clear_dirty("c1");
        assert_eq!(s.dirty_count(), 0);
    }

    #[test]
    fn serde_roundtrip_preserves_assignments_and_ledger() {
        let mut s = store();
        let g = s.create_group("G").unwrap();
        s.add_member(&g, "u1");
        s.upsert_assignment("c1", Principal::group(&g), "viewer");
        s.upsert_assignment("c1", Principal::user("u2"), "owner");
        s.set_managed(
            "c1",
            ManagedPermission {
                permission_id: "42".into(),
                principal_guid: "u1".into(),
                role: "viewer".into(),
            },
        );
        s.mark_dirty("c1");

        let text = serde_json::to_string_pretty(&s).unwrap();
        let restored: LocalStore = serde_json::from_str(&text).unwrap();
        assert_eq!(restored, s);
    }

    #[test]
    fn assignment_json_uses_principal_type_tag() {
        let a = Assignment {
            role: "viewer".into(),
            principal: Principal::group("g1"),
        };
        let text = serde_json::to_string(&a).unwrap();
        assert!(text.contains("\"principal_type\":\"group\""), "{text}");
        assert!(text.contains("\"group_id\":\"g1\""), "{text}");
    }

    #[test]
    fn load_missing_file_returns_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.json");
        let s = LocalStore::load(&path).unwrap();
        assert!(s.groups.is_empty());
        assert_eq!(s.version, STORE_VERSION);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("access.json");
        let mut s = store();
        let g = s.create_group("Analysts").unwrap();
        s.add_member(&g, "u1");
        s.upsert_assignment("c1", Principal::group(&g), "viewer");
        s.save(&path).unwrap();

        let restored = LocalStore::load(&path).unwrap();
        assert_eq!(
            restored.group_by_name("Analysts").unwrap().members,
            vec!["u1"]
        );
        assert_eq!(restored.assignments_for("c1").len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn load_rejects_newer_store_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("access.json");
        std::fs::write(&path, r#"{"version":999}"#).unwrap();
        let err = LocalStore::load(&path).unwrap_err();
        assert!(err.to_string().contains("newer than this build"));
    }
}
