use chrono::Utc;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use futures::StreamExt;
use fuzzy_matcher::skim::SkimMatcherV2;
use fuzzy_matcher::FuzzyMatcher;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use tokio::sync::mpsc;

use crate::api::client::ConnectClient;
use crate::api::types::{ContentItem, Permission, User};
use crate::config::{default_access_path, Config};
use crate::error::AppError;
use crate::store::{LocalGroup, LocalStore, ManagedPermission, Principal, ROLE_OPTIONS};
use crate::sync::{
    plan_app, AppPlan, ConflictKind, PlanInput, SyncError, SyncOp, SyncOpKind, SyncPlan,
};
use crate::ui::theme::Palette;
use crate::util::{expand_tilde, normalize_server_url};

const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub const ROLE_HELP: [(&str, &str); 3] = [
    ("viewer", "View content"),
    (
        "reviewer",
        "View content and drafts; cannot deploy or change settings",
    ),
    (
        "owner",
        "Collaborator: deploy, change settings, and manage access",
    ),
];

pub const ACCESS_OPTIONS: [(&str, &str, &str); 3] = [
    (
        "acl",
        "Specific users or groups",
        "Only listed users/groups and collaborators can view",
    ),
    (
        "logged_in",
        "All signed-in users",
        "Every Connect user can view this content",
    ),
    (
        "all",
        "Anyone, including anonymous visitors",
        "Public on the internet; use with care",
    ),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Page {
    Users,
    Groups,
    Applications,
    Settings,
}

impl Page {
    pub fn index(&self) -> usize {
        match self {
            Page::Users => 0,
            Page::Groups => 1,
            Page::Applications => 2,
            Page::Settings => 3,
        }
    }

    pub fn from_index(i: usize) -> Self {
        match i {
            0 => Page::Users,
            1 => Page::Groups,
            2 => Page::Applications,
            _ => Page::Settings,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Page::Users => "Users",
            Page::Groups => "Groups",
            Page::Applications => "Applications",
            Page::Settings => "Settings",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadState {
    Idle,
    Loading,
    Loaded,
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusLevel {
    Info,
    Success,
    Error,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cursor {
    pub selected: usize,
    pub sub_selected: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct AppEntry {
    pub item: ContentItem,
}

#[derive(Debug, Clone)]
pub enum PickerKind {
    GroupForUser { user_guid: String },
    UserForGroup { group_id: String },
    PrincipalForApp { content_guid: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerItemKind {
    User,
    Group,
}

#[derive(Debug, Clone)]
pub struct PickerItem {
    pub kind: PickerItemKind,
    pub key: String,
    pub label: String,
    pub detail: String,
    pub existing_role: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PickerState {
    pub kind: PickerKind,
    pub title: String,
    pub query: String,
    pub selected: usize,
    pub candidates: Vec<PickerItem>,
}

#[derive(Debug, Clone)]
pub struct RolePickerState {
    pub content_guid: String,
    pub content_label: String,
    pub principal: Principal,
    pub principal_label: String,
    pub selected: usize,
    pub current_role: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AccessPickerState {
    pub content_guid: String,
    pub content_label: String,
    pub current: String,
    pub selected: usize,
}

#[derive(Debug, Clone)]
pub enum NameInputKind {
    NewGroup,
    RenameGroup(String),
}

#[derive(Debug, Clone)]
pub struct NameInputState {
    pub kind: NameInputKind,
    pub buffer: String,
}

#[derive(Debug, Clone)]
pub enum PendingAction {
    RemoveGroupMember {
        group_id: String,
        group_name: String,
        user_guid: String,
        user_label: String,
        affected_apps: usize,
    },
    DeleteGroup {
        group_id: String,
        group_name: String,
        member_count: usize,
        assignment_count: usize,
    },
    RemoveAssignment {
        content_guid: String,
        content_label: String,
        principal: Principal,
        principal_label: String,
        role: String,
        affected_users: usize,
    },
    SetAccessType {
        content_guid: String,
        content_label: String,
        old: String,
        new: String,
    },
}

#[derive(Debug, Clone)]
pub struct PermissionsPopup {
    pub content_guid: String,
    pub content_label: String,
    pub access_type: String,
    pub permissions: Vec<Permission>,
    pub managed: Vec<ManagedPermission>,
    pub loading: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum SyncState {
    Planning,
    /// Re-fetching Connect permissions before applying, to make sure the plan
    /// the user reviewed is still accurate.
    Revalidating(SyncPlan),
    Ready(SyncPlan),
    Applying {
        plan: SyncPlan,
        total: usize,
        done: usize,
        failed: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignmentKind {
    User,
    Group,
}

impl AssignmentKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Group => "group",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AssignmentView {
    pub assignment: crate::store::Assignment,
    pub kind: AssignmentKind,
    pub label: String,
    pub detail: String,
    pub affected_users: usize,
    sort_key: (u8, String),
}

pub enum AppEvent {
    UsersFetched(Result<Vec<User>, String>),
    ContentFetched(Result<Vec<ContentItem>, String>),
    PermissionsFetched {
        content_guid: String,
        result: Result<Vec<Permission>, String>,
    },
    AccessTypeUpdated {
        content_guid: String,
        access_type: String,
        result: Result<(), String>,
    },
    SyncPlanReady {
        generation: u64,
        plan: SyncPlan,
        revalidate: bool,
    },
    SyncOpComplete {
        op: SyncOp,
        result: Result<Option<String>, String>,
    },
    SyncApplyFinished,
}

pub struct App {
    pub page: Page,
    pub config: Config,
    pub store: LocalStore,

    pub users: Vec<User>,
    pub apps: Vec<AppEntry>,
    pub user_labels: HashMap<String, String>,

    pub users_load: LoadState,
    pub apps_load: LoadState,

    pub sidebar_focused: bool,
    pub should_quit: bool,

    pub users_cursor: Cursor,
    pub groups_cursor: Cursor,
    pub apps_cursor: Cursor,

    pub expanded_users: HashSet<String>,
    pub expanded_groups: HashSet<String>,
    pub expanded_apps: HashSet<String>,

    pub filter_query: String,
    pub filter_editing: bool,
    pub matcher: SkimMatcherV2,

    pub palette: Palette,

    pub picker: Option<PickerState>,
    pub role_picker: Option<RolePickerState>,
    pub access_picker: Option<AccessPickerState>,
    pub name_input: Option<NameInputState>,
    pub confirm: Option<PendingAction>,
    /// Typed phrase for the public-access confirmation.
    pub confirm_typed: String,
    pub permissions_popup: Option<PermissionsPopup>,

    pub sync_state: Option<SyncState>,
    pub sync_generation: u64,
    pub sync_failed: HashSet<String>,
    pub sync_error_messages: Vec<String>,

    pub settings_selected: usize,
    pub settings_editing: bool,
    pub settings_edit_buffer: String,

    pub status_message: Option<(String, StatusLevel, u8)>,
    pub spinner_frame: usize,
    pub pending_fetches: usize,

    pub server_mismatch: Option<(String, String)>,

    pub config_path: PathBuf,

    pub tx: mpsc::Sender<AppEvent>,
    pub rx: mpsc::Receiver<AppEvent>,
}

impl App {
    pub fn new() -> Result<Self, AppError> {
        let mut config = Config::load()?;
        if config.access_path.trim().is_empty() {
            config.access_path = default_access_path();
        }
        let path = expand_tilde(&config.access_path);
        let store = LocalStore::load(&path)?;

        let config_path = Config::config_path();
        let mut app = Self::with_state(config, store, Vec::new(), Vec::new());
        app.config_path = config_path;
        app.page = if app.server_mismatch.is_some() || !app.config.is_configured() {
            Page::Settings
        } else {
            Page::Users
        };
        app.load_on_startup();
        Ok(app)
    }

    pub fn with_state(
        config: Config,
        mut store: LocalStore,
        users: Vec<User>,
        apps: Vec<ContentItem>,
    ) -> Self {
        if store.server_url.trim().is_empty() && !config.server_url.trim().is_empty() {
            store.server_url = config.server_url.trim().to_string();
        }

        let (tx, rx) = mpsc::channel(256);
        let palette = Palette::new(config.theme.clone());
        let server_mismatch = compute_server_mismatch(&store, &config);
        let users_load = if users.is_empty() {
            LoadState::Idle
        } else {
            LoadState::Loaded
        };
        let apps_load = if apps.is_empty() {
            LoadState::Idle
        } else {
            LoadState::Loaded
        };

        let mut app = Self {
            page: Page::Users,
            config,
            store,
            users,
            apps: apps.into_iter().map(|item| AppEntry { item }).collect(),
            user_labels: HashMap::new(),
            users_load,
            apps_load,
            sidebar_focused: true,
            should_quit: false,
            users_cursor: Cursor::default(),
            groups_cursor: Cursor::default(),
            apps_cursor: Cursor::default(),
            expanded_users: HashSet::new(),
            expanded_groups: HashSet::new(),
            expanded_apps: HashSet::new(),
            filter_query: String::new(),
            filter_editing: false,
            matcher: SkimMatcherV2::default(),
            palette,
            picker: None,
            role_picker: None,
            access_picker: None,
            name_input: None,
            confirm: None,
            confirm_typed: String::new(),
            permissions_popup: None,
            sync_state: None,
            sync_generation: 0,
            sync_failed: HashSet::new(),
            sync_error_messages: Vec::new(),
            settings_selected: 0,
            settings_editing: false,
            settings_edit_buffer: String::new(),
            status_message: None,
            spinner_frame: 0,
            pending_fetches: 0,
            server_mismatch,
            config_path: Config::config_path(),
            tx,
            rx,
        };
        app.sort_users();
        app.sort_apps();
        app.rebuild_user_labels();
        app
    }

    pub fn access_path(&self) -> PathBuf {
        if self.config.access_path.trim().is_empty() {
            LocalStore::default_path()
        } else {
            expand_tilde(&self.config.access_path)
        }
    }

    pub fn save_store(&mut self) -> bool {
        if self.store.server_url.trim().is_empty() && !self.config.server_url.trim().is_empty() {
            self.store.server_url = self.config.server_url.trim().to_string();
        }
        let path = self.access_path();
        match self.store.save(&path) {
            Ok(()) => true,
            Err(e) => {
                self.set_status(
                    format!("Could not save access file: {}", e),
                    StatusLevel::Error,
                );
                false
            }
        }
    }

    pub fn save_config(&mut self) -> bool {
        let path = self.config_path.clone();
        match self.config.save_to(&path) {
            Ok(()) => true,
            Err(e) => {
                self.set_status(format!("Could not save config: {}", e), StatusLevel::Error);
                false
            }
        }
    }

    pub fn spinner(&self) -> &'static str {
        SPINNER_FRAMES[self.spinner_frame % SPINNER_FRAMES.len()]
    }

    pub fn on_tick(&mut self) {
        self.spinner_frame = self.spinner_frame.wrapping_add(1);
        if let Some((_, _, ref mut ticks)) = self.status_message {
            if *ticks > 0 {
                *ticks -= 1;
            } else {
                self.status_message = None;
            }
        }
    }

    pub fn set_status(&mut self, message: String, level: StatusLevel) {
        self.status_message = Some((message, level, 16));
    }

    pub fn set_status_long(&mut self, message: String, level: StatusLevel) {
        self.status_message = Some((message, level, 48));
    }

    // -----------------------------------------------------------------
    // Refresh
    // -----------------------------------------------------------------

    pub fn load_on_startup(&mut self) {
        if let Some((stored, configured)) = &self.server_mismatch {
            self.set_status(
                format!(
                    "Access file belongs to {} but the configured server is {}. Change the access file path in Settings.",
                    stored, configured
                ),
                StatusLevel::Error,
            );
            return;
        }
        if !self.config.is_configured() {
            return;
        }
        self.trigger_refresh();
    }

    pub fn trigger_refresh(&mut self) {
        if let Some((stored, configured)) = &self.server_mismatch {
            self.set_status(
                format!(
                    "Refusing to load: access file belongs to {} but the configured server is {}.",
                    stored, configured
                ),
                StatusLevel::Error,
            );
            return;
        }
        if !self.config.is_configured() {
            self.set_status(
                "Configure the server URL and API key in Settings first".into(),
                StatusLevel::Error,
            );
            return;
        }
        if matches!(self.users_load, LoadState::Loading)
            || matches!(self.apps_load, LoadState::Loading)
        {
            self.set_status("A refresh is already in progress".into(), StatusLevel::Info);
            return;
        }

        self.users_load = LoadState::Loading;
        self.apps_load = LoadState::Loading;
        self.pending_fetches = 2;

        let client = ConnectClient::new(&self.config.server_url, &self.config.api_key);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = client.list_users().await.map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::UsersFetched(result)).await;
        });

        let client = ConnectClient::new(&self.config.server_url, &self.config.api_key);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = client.list_content().await.map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::ContentFetched(result)).await;
        });
    }

    fn finish_base_fetch(&mut self) {
        self.clamp_cursors();
        if self.pending_fetches > 0 {
            return;
        }
        let users_ok = matches!(self.users_load, LoadState::Loaded);
        let apps_ok = matches!(self.apps_load, LoadState::Loaded);
        if users_ok && apps_ok {
            self.config.last_refresh = Some(Utc::now().to_rfc3339());
            let _ = self.save_config();
            self.set_status(
                format!(
                    "Loaded {} users and {} applications",
                    self.users.len(),
                    self.apps.len()
                ),
                StatusLevel::Success,
            );
        } else {
            self.set_status(
                "Some data could not be loaded — see the page errors".into(),
                StatusLevel::Error,
            );
        }
    }

    // -----------------------------------------------------------------
    // Event handling
    // -----------------------------------------------------------------

    pub fn handle_app_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::UsersFetched(result) => {
                match result {
                    Ok(users) => {
                        self.users = users;
                        self.sort_users();
                        self.rebuild_user_labels();
                        self.users_load = LoadState::Loaded;
                        self.users_cursor = Cursor::default();
                        self.expanded_users.clear();
                    }
                    Err(e) => {
                        self.users_load = LoadState::Error(e.clone());
                        self.set_status(format!("Could not load users: {}", e), StatusLevel::Error);
                    }
                }
                self.pending_fetches = self.pending_fetches.saturating_sub(1);
                self.finish_base_fetch();
            }
            AppEvent::ContentFetched(result) => {
                match result {
                    Ok(items) => {
                        self.apps = items.into_iter().map(|item| AppEntry { item }).collect();
                        self.sort_apps();
                        self.apps_load = LoadState::Loaded;
                        self.apps_cursor = Cursor::default();
                        self.expanded_apps.clear();
                    }
                    Err(e) => {
                        self.apps_load = LoadState::Error(e.clone());
                        self.set_status(
                            format!("Could not load applications: {}", e),
                            StatusLevel::Error,
                        );
                    }
                }
                self.pending_fetches = self.pending_fetches.saturating_sub(1);
                self.finish_base_fetch();
            }
            AppEvent::PermissionsFetched {
                content_guid,
                result,
            } => {
                if let Some(popup) = &mut self.permissions_popup {
                    if popup.content_guid == content_guid {
                        popup.loading = false;
                        match result {
                            Ok(permissions) => {
                                popup.permissions = permissions;
                                popup.error = None;
                            }
                            Err(e) => {
                                popup.error = Some(e);
                            }
                        }
                    }
                }
            }
            AppEvent::AccessTypeUpdated {
                content_guid,
                access_type,
                result,
            } => match result {
                Ok(()) => {
                    if let Some(app) = self.apps.iter_mut().find(|a| a.item.guid == content_guid) {
                        app.item.access_type = Some(access_type.clone());
                    }
                    let mut msg = format!("Access type set to {}.", access_type);
                    if access_type == "acl"
                        && !self.store.assignments_for(&content_guid).is_empty()
                        && self.store.is_dirty(&content_guid)
                    {
                        msg.push_str(" Press Ctrl+U to apply pending assignments.");
                    }
                    self.set_status(msg, StatusLevel::Success);
                }
                Err(e) => {
                    self.set_status(
                        format!("Could not change access type: {}", e),
                        StatusLevel::Error,
                    );
                }
            },
            AppEvent::SyncPlanReady {
                generation,
                plan,
                revalidate,
            } => {
                self.handle_sync_plan_ready(generation, plan, revalidate);
            }
            AppEvent::SyncOpComplete { op, result } => {
                self.handle_sync_op_complete(op, result);
            }
            AppEvent::SyncApplyFinished => {
                self.handle_sync_apply_finished();
            }
        }
    }

    // -----------------------------------------------------------------
    // Data helpers
    // -----------------------------------------------------------------

    pub fn sort_users(&mut self) {
        self.users.sort_by(|a, b| {
            a.sort_key()
                .cmp(&b.sort_key())
                .then_with(|| a.guid.cmp(&b.guid))
        });
    }

    pub fn sort_apps(&mut self) {
        self.apps.sort_by(|a, b| {
            // Keep owner/contributor content first, archived content last.
            (!a.item.is_owner_or_contributor())
                .cmp(&(!b.item.is_owner_or_contributor()))
                .then_with(|| a.item.archived.cmp(&b.item.archived))
                .then_with(|| {
                    a.item
                        .display_title()
                        .to_lowercase()
                        .cmp(&b.item.display_title().to_lowercase())
                })
                .then_with(|| a.item.guid.cmp(&b.item.guid))
        });
    }

    pub fn rebuild_user_labels(&mut self) {
        self.user_labels = self
            .users
            .iter()
            .map(|u| (u.guid.clone(), u.label()))
            .collect();
    }

    pub fn user_label(&self, guid: &str) -> String {
        self.user_labels
            .get(guid)
            .cloned()
            .unwrap_or_else(|| guid.to_string())
    }

    pub fn app_by_guid(&self, guid: &str) -> Option<&AppEntry> {
        self.apps.iter().find(|a| a.item.guid == guid)
    }

    pub fn visible_user_indices(&self) -> Vec<usize> {
        self.users
            .iter()
            .enumerate()
            .filter(|(_, u)| self.filter_matches(&u.search_text()))
            .map(|(i, _)| i)
            .collect()
    }

    pub fn visible_group_indices(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = self
            .store
            .groups
            .iter()
            .enumerate()
            .filter(|(_, g)| self.filter_matches(&g.name))
            .map(|(i, _)| i)
            .collect();
        indices.sort_by(|&a, &b| {
            self.store.groups[a]
                .name
                .to_lowercase()
                .cmp(&self.store.groups[b].name.to_lowercase())
                .then_with(|| self.store.groups[a].id.cmp(&self.store.groups[b].id))
        });
        indices
    }

    pub fn visible_app_indices(&self) -> Vec<usize> {
        self.apps
            .iter()
            .enumerate()
            .filter(|(_, a)| self.filter_matches(&a.item.search_text()))
            .map(|(i, _)| i)
            .collect()
    }

    pub fn filter_matches(&self, text: &str) -> bool {
        if self.filter_query.is_empty() {
            return true;
        }
        self.matcher.fuzzy_match(text, &self.filter_query).is_some()
    }

    pub fn filtered_count(&self) -> usize {
        match self.page {
            Page::Users => self.visible_user_indices().len(),
            Page::Groups => self.visible_group_indices().len(),
            Page::Applications => self.visible_app_indices().len(),
            Page::Settings => 0,
        }
    }

    pub fn selected_user(&self) -> Option<&User> {
        let visible = self.visible_user_indices();
        let idx = *visible.get(self.users_cursor.selected)?;
        self.users.get(idx)
    }

    pub fn selected_group(&self) -> Option<&LocalGroup> {
        let visible = self.visible_group_indices();
        let idx = *visible.get(self.groups_cursor.selected)?;
        self.store.groups.get(idx)
    }

    pub fn selected_app(&self) -> Option<&AppEntry> {
        let visible = self.visible_app_indices();
        let idx = *visible.get(self.apps_cursor.selected)?;
        self.apps.get(idx)
    }

    pub fn groups_for_user_sorted(&self, user_guid: &str) -> Vec<&LocalGroup> {
        self.store.groups_for_user(user_guid)
    }

    pub fn members_for_group_sorted(&self, group_id: &str) -> Vec<String> {
        let mut members = self.store.members_for_group(group_id).to_vec();
        members.sort_by_key(|m| self.user_label(m).to_lowercase());
        members
    }

    pub fn selected_group_for_user(&self) -> Option<&LocalGroup> {
        let user = self.selected_user()?;
        let groups = self.store.groups_for_user(&user.guid);
        groups.get(self.users_cursor.sub_selected?).copied()
    }

    pub fn selected_member_for_group(&self) -> Option<String> {
        let group = self.selected_group()?;
        let members = self.members_for_group_sorted(&group.id);
        members.get(self.groups_cursor.sub_selected?).cloned()
    }

    pub fn assignment_views(&self, content_guid: &str) -> Vec<AssignmentView> {
        let mut views = Vec::new();
        for assignment in self.store.assignments_for(content_guid) {
            match &assignment.principal {
                Principal::Group { group_id } => {
                    let group = self.store.group(group_id);
                    let name = group
                        .map(|g| g.name.clone())
                        .unwrap_or_else(|| "(missing group)".to_string());
                    let members = group.map(|g| g.members.len()).unwrap_or(0);
                    views.push(AssignmentView {
                        assignment: assignment.clone(),
                        kind: AssignmentKind::Group,
                        label: format!("#{}", name),
                        detail: format!("{} member(s)", members),
                        affected_users: members,
                        sort_key: (0, format!("#{}", name).to_lowercase()),
                    });
                }
                Principal::User { user_guid } => {
                    let label = self.user_label(user_guid);
                    views.push(AssignmentView {
                        assignment: assignment.clone(),
                        kind: AssignmentKind::User,
                        label: label.clone(),
                        detail: "Direct".to_string(),
                        affected_users: 1,
                        sort_key: (1, label.to_lowercase()),
                    });
                }
            }
        }
        views.sort_by(|a, b| a.sort_key.cmp(&b.sort_key));
        views
    }

    pub fn selected_assignment_view(&self) -> Option<AssignmentView> {
        let app = self.selected_app()?;
        let views = self.assignment_views(&app.item.guid);
        views.get(self.apps_cursor.sub_selected?).cloned()
    }

    pub fn user_child_count(&self, user_guid: &str) -> usize {
        self.store.groups_for_user(user_guid).len()
    }

    pub fn users_flat_index(&self) -> usize {
        let visible = self.visible_user_indices();
        let rows: Vec<(String, usize, bool)> = visible
            .iter()
            .map(|&i| {
                let user = &self.users[i];
                (
                    user.guid.clone(),
                    self.user_child_count(&user.guid),
                    self.expanded_users.contains(&user.guid),
                )
            })
            .collect();
        flat_index(&rows, &self.users_cursor)
    }

    pub fn groups_flat_index(&self) -> usize {
        let visible = self.visible_group_indices();
        let rows: Vec<(String, usize, bool)> = visible
            .iter()
            .map(|&i| {
                let group = &self.store.groups[i];
                (
                    group.id.clone(),
                    group.members.len(),
                    self.expanded_groups.contains(&group.id),
                )
            })
            .collect();
        flat_index(&rows, &self.groups_cursor)
    }

    pub fn apps_flat_index(&self) -> usize {
        let visible = self.visible_app_indices();
        let rows: Vec<(String, usize, bool)> = visible
            .iter()
            .map(|&i| {
                let app = &self.apps[i];
                (
                    app.item.guid.clone(),
                    self.assignment_views(&app.item.guid).len(),
                    self.expanded_apps.contains(&app.item.guid),
                )
            })
            .collect();
        let mine = visible
            .iter()
            .filter(|&&i| self.apps[i].item.is_owner_or_contributor())
            .count();
        let other = visible.len() - mine;
        let headers_before = if self.apps_cursor.selected < mine {
            usize::from(mine > 0)
        } else {
            usize::from(mine > 0 && other > 0) + usize::from(mine > 0 && other > 0)
        };
        flat_index(&rows, &self.apps_cursor) + headers_before
    }

    pub fn clamp_cursors(&mut self) {
        let visible = self.visible_user_indices();
        let counts: Vec<usize> = visible
            .iter()
            .map(|&i| {
                let guid = &self.users[i].guid;
                if self.expanded_users.contains(guid) {
                    self.store.groups_for_user(guid).len()
                } else {
                    0
                }
            })
            .collect();
        clamp_cursor(&mut self.users_cursor, &counts);

        let visible = self.visible_group_indices();
        let counts: Vec<usize> = visible
            .iter()
            .map(|&i| {
                let group = &self.store.groups[i];
                if self.expanded_groups.contains(&group.id) {
                    group.members.len()
                } else {
                    0
                }
            })
            .collect();
        clamp_cursor(&mut self.groups_cursor, &counts);

        let visible = self.visible_app_indices();
        let counts: Vec<usize> = visible
            .iter()
            .map(|&i| {
                let guid = &self.apps[i].item.guid;
                if self.expanded_apps.contains(guid) {
                    self.assignment_views(guid).len()
                } else {
                    0
                }
            })
            .collect();
        clamp_cursor(&mut self.apps_cursor, &counts);
    }

    fn current_cursor(&self) -> &Cursor {
        match self.page {
            Page::Users => &self.users_cursor,
            Page::Groups => &self.groups_cursor,
            Page::Applications => &self.apps_cursor,
            Page::Settings => &self.users_cursor,
        }
    }

    fn current_cursor_mut(&mut self) -> &mut Cursor {
        match self.page {
            Page::Users => &mut self.users_cursor,
            Page::Groups => &mut self.groups_cursor,
            Page::Applications => &mut self.apps_cursor,
            Page::Settings => &mut self.users_cursor,
        }
    }

    // -----------------------------------------------------------------
    // Picker helpers
    // -----------------------------------------------------------------

    pub fn picker_filtered_items(&self) -> Vec<&PickerItem> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        if picker.query.is_empty() {
            return picker.candidates.iter().collect();
        }
        picker
            .candidates
            .iter()
            .filter(|item| {
                let haystack = format!("{} {}", item.label, item.detail);
                self.matcher.fuzzy_match(&haystack, &picker.query).is_some()
            })
            .collect()
    }

    fn open_group_picker_for_user(&mut self) {
        let (user_guid, user_label) = {
            let Some(user) = self.selected_user() else {
                return;
            };
            (user.guid.clone(), user.label())
        };

        if self.store.groups.is_empty() {
            self.set_status(
                "No local groups yet. Create one on the Groups page.".into(),
                StatusLevel::Info,
            );
            return;
        }

        let mut candidates: Vec<PickerItem> = self
            .store
            .groups
            .iter()
            .filter(|g| !g.members.iter().any(|m| m == &user_guid))
            .map(|g| PickerItem {
                kind: PickerItemKind::Group,
                key: g.id.clone(),
                label: format!("#{}", g.name),
                detail: format!("{} member(s)", g.members.len()),
                existing_role: None,
            })
            .collect();
        candidates.sort_by_key(|a| a.label.to_lowercase());

        if candidates.is_empty() {
            self.set_status(
                format!("{} is already in every local group", user_label),
                StatusLevel::Info,
            );
            return;
        }

        self.picker = Some(PickerState {
            kind: PickerKind::GroupForUser { user_guid },
            title: format!(" Add {} to a group ", user_label),
            query: String::new(),
            selected: 0,
            candidates,
        });
    }

    fn open_user_picker_for_group(&mut self) {
        let (group_id, group_name) = {
            let Some(group) = self.selected_group() else {
                return;
            };
            (group.id.clone(), group.name.clone())
        };

        if self.users.is_empty() {
            self.set_status(
                "Connect users are not loaded. Press Ctrl+P to refresh.".into(),
                StatusLevel::Error,
            );
            return;
        }

        let mut candidates: Vec<PickerItem> = self
            .users
            .iter()
            .filter(|u| {
                !self
                    .store
                    .members_for_group(&group_id)
                    .iter()
                    .any(|m| m == &u.guid)
            })
            .map(|u| PickerItem {
                kind: PickerItemKind::User,
                key: u.guid.clone(),
                label: u.label(),
                detail: u.user_role.clone(),
                existing_role: None,
            })
            .collect();
        candidates.sort_by_key(|a| a.label.to_lowercase());

        if candidates.is_empty() {
            self.set_status(
                format!("Every loaded user is already in #{}", group_name),
                StatusLevel::Info,
            );
            return;
        }

        self.picker = Some(PickerState {
            kind: PickerKind::UserForGroup { group_id },
            title: format!(" Add a user to #{} ", group_name),
            query: String::new(),
            selected: 0,
            candidates,
        });
    }

    fn open_principal_picker_for_app(&mut self) {
        let (content_guid, content_label) = {
            let Some(app) = self.selected_app() else {
                return;
            };
            (app.item.guid.clone(), app.item.display_title().to_string())
        };

        let desired = self.store.desired_permissions(&content_guid);

        let mut groups: Vec<PickerItem> = self
            .store
            .groups
            .iter()
            .map(|g| {
                let principal = Principal::group(&g.id);
                let existing_role = self
                    .store
                    .assignment_role(&content_guid, &principal)
                    .map(str::to_string);
                let suffix = existing_role
                    .as_deref()
                    .map(|r| format!(" · assigned {}", r))
                    .unwrap_or_default();
                PickerItem {
                    kind: PickerItemKind::Group,
                    key: g.id.clone(),
                    label: format!("#{}", g.name),
                    detail: format!("Local group · {} member(s){}", g.members.len(), suffix),
                    existing_role,
                }
            })
            .collect();
        groups.sort_by_key(|a| a.label.to_lowercase());

        let mut users: Vec<PickerItem> = self
            .users
            .iter()
            .map(|u| {
                let principal = Principal::user(&u.guid);
                let existing_role = self
                    .store
                    .assignment_role(&content_guid, &principal)
                    .map(str::to_string);
                let mut detail = if u.user_role.is_empty() {
                    "Connect user".to_string()
                } else {
                    format!("Connect user · {}", u.user_role)
                };
                if existing_role.is_none() {
                    if let Some(entry) = desired.get(&u.guid) {
                        detail.push_str(&format!(" · via {}", entry.sources.join(", ")));
                    }
                } else if let Some(role) = &existing_role {
                    detail.push_str(&format!(" · assigned {}", role));
                }
                PickerItem {
                    kind: PickerItemKind::User,
                    key: u.guid.clone(),
                    label: u.label(),
                    detail,
                    existing_role,
                }
            })
            .collect();
        users.sort_by_key(|a| a.label.to_lowercase());

        let mut candidates = groups;
        candidates.extend(users);

        if candidates.is_empty() {
            self.set_status(
                "No users or local groups available. Load users (Ctrl+P) or create a group.".into(),
                StatusLevel::Error,
            );
            return;
        }

        self.picker = Some(PickerState {
            kind: PickerKind::PrincipalForApp { content_guid },
            title: format!(" Assign access to {} ", content_label),
            query: String::new(),
            selected: 0,
            candidates,
        });
    }

    fn select_picker_item(&mut self) {
        let Some(picker) = self.picker.clone() else {
            return;
        };
        let filtered = self.picker_filtered_items();
        let Some(item) = filtered.get(picker.selected).map(|item| (*item).clone()) else {
            return;
        };

        match &picker.kind {
            PickerKind::GroupForUser { user_guid } => {
                let group_name = self.store.group_name(&item.key);
                let user_label = self.user_label(user_guid);
                if self.store.add_member(&item.key, user_guid) {
                    self.save_store();
                    let affected = self.store.mark_dirty_for_group(&item.key);
                    self.save_store();
                    self.picker = None;
                    self.select_user_group(user_guid, &item.key);
                    let suffix = pending_suffix(affected);
                    self.set_status(
                        format!("Added {} to #{} — {}", user_label, group_name, suffix),
                        StatusLevel::Success,
                    );
                } else {
                    self.picker = None;
                    self.set_status(
                        format!("{} is already in #{}", user_label, group_name),
                        StatusLevel::Info,
                    );
                }
            }
            PickerKind::UserForGroup { group_id } => {
                let user_label = self.user_label(&item.key);
                let group_name = self.store.group_name(group_id);
                if self.store.add_member(group_id, &item.key) {
                    self.save_store();
                    let affected = self.store.mark_dirty_for_group(group_id);
                    self.save_store();
                    self.picker = None;
                    self.select_group_member(group_id, &item.key);
                    let suffix = pending_suffix(affected);
                    self.set_status(
                        format!("Added {} to #{} — {}", user_label, group_name, suffix),
                        StatusLevel::Success,
                    );
                } else {
                    self.picker = None;
                    self.set_status(
                        format!("{} is already in #{}", user_label, group_name),
                        StatusLevel::Info,
                    );
                }
            }
            PickerKind::PrincipalForApp { content_guid } => {
                let principal = match item.kind {
                    PickerItemKind::User => Principal::user(&item.key),
                    PickerItemKind::Group => Principal::group(&item.key),
                };
                let current_role = self
                    .store
                    .assignment_role(content_guid, &principal)
                    .map(str::to_string);
                let selected = current_role
                    .as_deref()
                    .and_then(|role| ROLE_OPTIONS.iter().position(|r| *r == role))
                    .unwrap_or(0);
                self.picker = None;
                self.role_picker = Some(RolePickerState {
                    content_guid: content_guid.clone(),
                    content_label: self
                        .app_by_guid(content_guid)
                        .map(|a| a.item.display_title().to_string())
                        .unwrap_or_else(|| content_guid.clone()),
                    principal,
                    principal_label: item.label,
                    selected,
                    current_role,
                });
            }
        }
    }

    fn select_user_group(&mut self, user_guid: &str, group_id: &str) {
        self.filter_query.clear();
        self.filter_editing = false;
        let visible = self.visible_user_indices();
        let pos = visible
            .iter()
            .position(|&i| self.users[i].guid == user_guid);
        if let Some(pos) = pos {
            self.page = Page::Users;
            self.sidebar_focused = false;
            self.users_cursor.selected = pos;
            self.expanded_users.insert(user_guid.to_string());
            let groups = self.store.groups_for_user(user_guid);
            let sub = groups.iter().position(|g| g.id == group_id);
            self.users_cursor.sub_selected = sub;
        }
    }

    fn select_group_by_id(&mut self, group_id: &str) {
        self.filter_query.clear();
        self.filter_editing = false;
        let visible = self.visible_group_indices();
        let pos = visible
            .iter()
            .position(|&i| self.store.groups[i].id == group_id);
        if let Some(pos) = pos {
            self.page = Page::Groups;
            self.sidebar_focused = false;
            self.groups_cursor.selected = pos;
            self.groups_cursor.sub_selected = None;
        }
    }

    fn select_group_member(&mut self, group_id: &str, user_guid: &str) {
        self.filter_query.clear();
        self.filter_editing = false;
        let visible = self.visible_group_indices();
        let pos = visible
            .iter()
            .position(|&i| self.store.groups[i].id == group_id);
        if let Some(pos) = pos {
            self.page = Page::Groups;
            self.sidebar_focused = false;
            self.groups_cursor.selected = pos;
            self.expanded_groups.insert(group_id.to_string());
            let members = self.members_for_group_sorted(group_id);
            self.groups_cursor.sub_selected = members.iter().position(|m| m == user_guid);
        }
    }

    fn select_app_assignment(&mut self, content_guid: &str, principal: &Principal) {
        self.filter_query.clear();
        self.filter_editing = false;
        let visible = self.visible_app_indices();
        let pos = visible
            .iter()
            .position(|&i| self.apps[i].item.guid == content_guid);
        if let Some(pos) = pos {
            self.page = Page::Applications;
            self.sidebar_focused = false;
            self.apps_cursor.selected = pos;
            self.expanded_apps.insert(content_guid.to_string());
            let views = self.assignment_views(content_guid);
            self.apps_cursor.sub_selected = views
                .iter()
                .position(|v| &v.assignment.principal == principal);
        }
    }

    fn open_role_picker(
        &mut self,
        content_guid: String,
        content_label: String,
        principal: Principal,
        principal_label: String,
        current_role: Option<String>,
    ) {
        let selected = current_role
            .as_deref()
            .and_then(|role| ROLE_OPTIONS.iter().position(|r| *r == role))
            .unwrap_or(0);
        self.role_picker = Some(RolePickerState {
            content_guid,
            content_label,
            principal,
            principal_label,
            selected,
            current_role,
        });
    }

    fn open_role_picker_for_selected_assignment(&mut self) {
        let Some(view) = self.selected_assignment_view() else {
            return;
        };
        let Some(app) = self.selected_app() else {
            return;
        };
        let content_guid = app.item.guid.clone();
        let content_label = app.item.display_title().to_string();
        self.open_role_picker(
            content_guid,
            content_label,
            view.assignment.principal.clone(),
            view.label,
            Some(view.assignment.role),
        );
    }

    fn open_access_picker(&mut self) {
        let Some(app) = self.selected_app() else {
            return;
        };
        let current = app.item.access_type().to_string();
        let selected = ACCESS_OPTIONS
            .iter()
            .position(|(value, _, _)| *value == current)
            .unwrap_or(0);
        self.access_picker = Some(AccessPickerState {
            content_guid: app.item.guid.clone(),
            content_label: app.item.display_title().to_string(),
            current,
            selected,
        });
    }

    fn open_permissions_popup(&mut self) {
        if let Some((stored, configured)) = &self.server_mismatch {
            self.set_status(
                format!(
                    "Refusing to read: access file belongs to {} but the configured server is {}.",
                    stored, configured
                ),
                StatusLevel::Error,
            );
            return;
        }
        if !self.config.is_configured() {
            self.set_status(
                "Configure the server URL and API key in Settings first".into(),
                StatusLevel::Error,
            );
            return;
        }
        let Some(app) = self.selected_app() else {
            return;
        };
        let content_guid = app.item.guid.clone();
        let content_label = app.item.display_title().to_string();
        let access_type = app.item.access_type().to_string();
        let managed = self.store.managed_for(&content_guid).to_vec();

        self.permissions_popup = Some(PermissionsPopup {
            content_guid: content_guid.clone(),
            content_label,
            access_type,
            permissions: Vec::new(),
            managed,
            loading: true,
            error: None,
        });

        let client = ConnectClient::new(&self.config.server_url, &self.config.api_key);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = client
                .list_permissions(&content_guid)
                .await
                .map_err(|e| e.to_string());
            let _ = tx
                .send(AppEvent::PermissionsFetched {
                    content_guid,
                    result,
                })
                .await;
        });
    }

    // -----------------------------------------------------------------
    // Confirmation helpers
    // -----------------------------------------------------------------

    fn confirm_remove_group_member(&mut self) {
        let (user_guid, user_label, group_id, group_name) = {
            let Some(user) = self.selected_user() else {
                return;
            };
            let Some(group) = self.selected_group_for_user() else {
                return;
            };
            (
                user.guid.clone(),
                user.label(),
                group.id.clone(),
                group.name.clone(),
            )
        };
        let affected_apps = self.store.apps_with_group(&group_id).len();
        self.set_confirm(PendingAction::RemoveGroupMember {
            group_id,
            group_name,
            user_guid,
            user_label,
            affected_apps,
        });
    }

    fn confirm_delete_group(&mut self) {
        let Some(group) = self.selected_group() else {
            return;
        };
        let group_id = group.id.clone();
        let group_name = group.name.clone();
        let member_count = group.members.len();
        let assignment_count = self.store.apps_with_group(&group_id).len();
        self.set_confirm(PendingAction::DeleteGroup {
            group_id,
            group_name,
            member_count,
            assignment_count,
        });
    }

    fn confirm_remove_assignment(&mut self) {
        let Some(view) = self.selected_assignment_view() else {
            return;
        };
        let Some(app) = self.selected_app() else {
            return;
        };
        self.set_confirm(PendingAction::RemoveAssignment {
            content_guid: app.item.guid.clone(),
            content_label: app.item.display_title().to_string(),
            principal: view.assignment.principal.clone(),
            principal_label: view.label,
            role: view.assignment.role,
            affected_users: view.affected_users,
        });
    }

    pub fn execute_pending_action(&mut self) {
        let Some(action) = self.confirm.take() else {
            return;
        };
        self.confirm_typed.clear();
        match action {
            PendingAction::RemoveGroupMember {
                group_id,
                group_name,
                user_guid,
                user_label,
                ..
            } => {
                if self.store.remove_member(&group_id, &user_guid) {
                    self.save_store();
                    let affected = self.store.mark_dirty_for_group(&group_id);
                    self.save_store();
                    self.clamp_cursors();
                    self.set_status(
                        format!(
                            "Removed {} from #{} — {}",
                            user_label,
                            group_name,
                            pending_suffix(affected)
                        ),
                        StatusLevel::Success,
                    );
                }
            }
            PendingAction::DeleteGroup {
                group_id,
                group_name,
                member_count,
                ..
            } => {
                let affected = self.store.delete_group(&group_id);
                self.save_store();
                self.clamp_cursors();
                self.set_status(
                    format!(
                        "Deleted #{} ({} member(s)); {} app assignment(s) marked pending",
                        group_name,
                        member_count,
                        affected.len()
                    ),
                    StatusLevel::Success,
                );
            }
            PendingAction::RemoveAssignment {
                content_guid,
                content_label,
                principal,
                principal_label,
                role,
                affected_users,
            } => {
                if self.store.remove_assignment(&content_guid, &principal) {
                    self.save_store();
                    self.clamp_cursors();
                    let impact = if affected_users == 1 {
                        "1 user may lose access".to_string()
                    } else {
                        format!("up to {} users may lose access", affected_users)
                    };
                    self.set_status(
                        format!(
                            "Removed {} ({}) from {} — pending sync; {}",
                            principal_label, role, content_label, impact
                        ),
                        StatusLevel::Success,
                    );
                }
            }
            PendingAction::SetAccessType {
                content_guid,
                content_label,
                old,
                new,
            } => {
                if let Some((stored, configured)) = &self.server_mismatch {
                    self.set_status(
                        format!(
                            "Refusing to change {content_label}: access file belongs to {} but the server is {}",
                            stored, configured
                        ),
                        StatusLevel::Error,
                    );
                    return;
                }
                if !self.config.is_configured() {
                    self.set_status(
                        "Configure the server URL and API key in Settings first".into(),
                        StatusLevel::Error,
                    );
                    return;
                }
                let client = ConnectClient::new(&self.config.server_url, &self.config.api_key);
                let tx = self.tx.clone();
                let content_guid_clone = content_guid.clone();
                let access_type = new.clone();
                tokio::spawn(async move {
                    let result = client
                        .set_access_type(&content_guid_clone, &access_type)
                        .await
                        .map_err(|e| e.to_string());
                    let _ = tx
                        .send(AppEvent::AccessTypeUpdated {
                            content_guid: content_guid_clone,
                            access_type,
                            result,
                        })
                        .await;
                });
                self.set_status(
                    format!("Changing {} access from {} to {}…", content_label, old, new),
                    StatusLevel::Info,
                );
            }
        }
    }

    // -----------------------------------------------------------------
    // Sync
    // -----------------------------------------------------------------

    pub fn build_plan_inputs(&self) -> (Vec<PlanInput>, Vec<SyncError>) {
        let mut content_guids: BTreeSet<String> =
            self.store.all_assigned_content().into_iter().collect();
        for guid in self.store.managed_permissions.keys() {
            content_guids.insert(guid.clone());
        }
        for guid in &self.store.dirty_apps {
            content_guids.insert(guid.clone());
        }

        let known_users = if matches!(self.users_load, LoadState::Loaded) {
            Some(self.user_labels.clone())
        } else {
            None
        };

        let mut inputs = Vec::new();
        let mut errors = Vec::new();
        for content_guid in content_guids {
            let Some(entry) = self.app_by_guid(&content_guid) else {
                errors.push(SyncError {
                    content_guid,
                    content_label: "(content not visible)".to_string(),
                    message: "Content is no longer visible to this API key".to_string(),
                });
                continue;
            };
            inputs.push(PlanInput {
                content_guid: content_guid.clone(),
                content_label: entry.item.display_title().to_string(),
                access_type: entry.item.access_type().to_string(),
                owner_guid: entry.item.owner_guid.clone(),
                desired: self.store.desired_permissions(&content_guid),
                managed: self.store.managed_for(&content_guid).to_vec(),
                known_users: known_users.clone(),
                user_labels: self.user_labels.clone(),
            });
        }
        (inputs, errors)
    }

    pub fn trigger_sync(&mut self) {
        if self.sync_state.is_some() {
            return;
        }
        if let Some((stored, configured)) = &self.server_mismatch {
            self.set_status(
                format!(
                    "Refusing to sync: access file belongs to {} but the configured server is {}.",
                    stored, configured
                ),
                StatusLevel::Error,
            );
            return;
        }
        if !self.config.is_configured() {
            self.set_status(
                "Configure the server URL and API key in Settings first".into(),
                StatusLevel::Error,
            );
            return;
        }
        if self.store.server_url.trim().is_empty() {
            self.store.server_url = self.config.server_url.trim().to_string();
            self.save_store();
        }

        let (inputs, errors) = self.build_plan_inputs();
        if inputs.is_empty() {
            if errors.is_empty() {
                self.set_status(
                    "No local assignments or pending changes.".into(),
                    StatusLevel::Info,
                );
            } else {
                self.sync_generation += 1;
                self.sync_state = Some(SyncState::Ready(SyncPlan {
                    apps: Vec::new(),
                    errors,
                }));
            }
            return;
        }

        self.sync_failed.clear();
        self.sync_error_messages.clear();
        self.sync_state = Some(SyncState::Planning);
        self.spawn_plan_task(inputs, errors, false);
    }

    fn spawn_plan_task(
        &mut self,
        inputs: Vec<PlanInput>,
        errors: Vec<SyncError>,
        revalidate: bool,
    ) {
        self.sync_generation += 1;
        let generation = self.sync_generation;
        let client = ConnectClient::new(&self.config.server_url, &self.config.api_key);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let mut plan = SyncPlan {
                apps: Vec::new(),
                errors,
            };
            let results = futures::stream::iter(inputs.into_iter().map(|input| {
                let client = client.clone();
                async move {
                    match client.list_permissions(&input.content_guid).await {
                        Ok(current) => Ok(plan_app(&input, &current)),
                        Err(e) => Err(SyncError {
                            content_guid: input.content_guid,
                            content_label: input.content_label,
                            message: e.to_string(),
                        }),
                    }
                }
            }))
            .buffer_unordered(6)
            .collect::<Vec<Result<AppPlan, SyncError>>>()
            .await;

            for result in results {
                match result {
                    Ok(app) => plan.apps.push(app),
                    Err(error) => plan.errors.push(error),
                }
            }
            plan.apps.sort_by(|a, b| {
                a.content_label
                    .to_lowercase()
                    .cmp(&b.content_label.to_lowercase())
            });
            plan.errors.sort_by(|a, b| {
                a.content_label
                    .to_lowercase()
                    .cmp(&b.content_label.to_lowercase())
            });
            let _ = tx
                .send(AppEvent::SyncPlanReady {
                    generation,
                    plan,
                    revalidate,
                })
                .await;
        });
    }

    fn handle_sync_plan_ready(&mut self, generation: u64, plan: SyncPlan, revalidate: bool) {
        if generation != self.sync_generation {
            return;
        }

        if revalidate {
            let original = match self.sync_state.take() {
                Some(SyncState::Revalidating(original)) => original,
                other => {
                    self.sync_state = other;
                    return;
                }
            };

            if plans_equivalent(&original, &plan) {
                self.absorb_plan_side_effects(&plan);
                self.start_apply(plan);
            } else {
                self.finish_plan_review(
                    plan,
                    Some(
                        "Connect permissions changed while you were reviewing; review the updated plan.",
                    ),
                );
            }
        } else {
            if !matches!(self.sync_state, Some(SyncState::Planning)) {
                return;
            }
            self.finish_plan_review(plan, None);
        }
    }

    fn finish_plan_review(&mut self, mut plan: SyncPlan, override_status: Option<&str>) {
        self.absorb_plan_side_effects(&plan);
        let release_count: usize = plan.apps.iter().map(|a| a.releases.len()).sum();

        if plan.is_empty() {
            self.sync_state = None;
            if let Some(status) = override_status {
                self.set_status(status.to_string(), StatusLevel::Info);
            } else {
                let message = if release_count > 0 {
                    format!(
                        "Everything is in sync (cleaned up {} stale ledger entr{}).",
                        release_count,
                        if release_count == 1 { "y" } else { "ies" }
                    )
                } else {
                    "Everything is in sync.".to_string()
                };
                self.set_status(message, StatusLevel::Success);
            }
            return;
        }

        // The plan is already sorted; keep only rows that need attention.
        plan.apps
            .retain(|app| app.has_changes() || app.has_conflicts());
        self.sync_state = Some(SyncState::Ready(plan));
        if let Some(status) = override_status {
            self.set_status(status.to_string(), StatusLevel::Info);
        }
    }

    fn absorb_plan_side_effects(&mut self, plan: &SyncPlan) {
        // Ledger entries for permissions deleted or changed outside the tool
        // are safe to drop without contacting Connect.
        for app in &plan.apps {
            for release in &app.releases {
                self.store
                    .remove_managed_by_id(&app.content_guid, &release.permission_id);
            }
        }
        for error in &plan.errors {
            self.store.mark_dirty(&error.content_guid);
        }
        for app in &plan.apps {
            if !app.has_changes() && !app.has_conflicts() {
                self.store.clear_dirty(&app.content_guid);
            }
        }
        self.save_store();
    }

    fn request_apply(&mut self) {
        let plan = match self.sync_state.take() {
            Some(SyncState::Ready(plan)) => plan,
            other => {
                self.sync_state = other;
                return;
            }
        };

        if !plan.has_changes() {
            let had_conflicts = plan.has_conflicts();
            let had_errors = plan.has_errors();
            self.sync_state = None;
            if had_conflicts || had_errors {
                self.set_status(
                    "No changes applied — resolve the conflicts/errors first.".into(),
                    StatusLevel::Error,
                );
            } else {
                self.set_status("No changes to apply.".into(), StatusLevel::Info);
            }
            return;
        }

        self.start_revalidation(plan);
    }

    fn start_revalidation(&mut self, plan: SyncPlan) {
        let (inputs, errors) = self.build_plan_inputs();
        if inputs.is_empty() {
            self.finish_plan_review(
                SyncPlan {
                    apps: Vec::new(),
                    errors,
                },
                None,
            );
            return;
        }

        self.sync_failed.clear();
        self.sync_error_messages.clear();
        self.sync_state = Some(SyncState::Revalidating(plan));
        self.spawn_plan_task(inputs, errors, true);
    }

    fn start_apply(&mut self, plan: SyncPlan) {
        let mut ops = Vec::new();
        for app in &plan.apps {
            ops.extend(app.adds.iter().cloned());
        }
        for app in &plan.apps {
            ops.extend(app.updates.iter().cloned());
        }
        for app in &plan.apps {
            ops.extend(app.removes.iter().cloned());
        }

        if ops.is_empty() {
            let had_conflicts = plan.has_conflicts();
            let had_errors = plan.has_errors();
            self.sync_state = None;
            if had_conflicts || had_errors {
                self.set_status(
                    "No changes applied — resolve the conflicts/errors first.".into(),
                    StatusLevel::Error,
                );
            } else {
                self.set_status("No changes to apply.".into(), StatusLevel::Info);
            }
            return;
        }

        let total = ops.len();
        self.sync_failed.clear();
        self.sync_error_messages.clear();
        self.sync_state = Some(SyncState::Applying {
            plan,
            total,
            done: 0,
            failed: 0,
        });
        self.set_status(
            format!("Applying {} change(s) to Connect…", total),
            StatusLevel::Info,
        );

        let client = ConnectClient::new(&self.config.server_url, &self.config.api_key);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            for op in ops {
                let result: Result<Option<String>, String> = match op.kind {
                    SyncOpKind::Add => client
                        .add_permission(&op.content_guid, &op.principal_guid, &op.role)
                        .await
                        .map(|p| p.id)
                        .map_err(|e| e.to_string()),
                    SyncOpKind::Update => match op.permission_id.as_deref() {
                        Some(id) => client
                            .update_permission(&op.content_guid, id, &op.principal_guid, &op.role)
                            .await
                            .map(|p| p.id)
                            .map_err(|e| e.to_string()),
                        None => Err("missing permission ID for update".to_string()),
                    },
                    SyncOpKind::Remove => match op.permission_id.as_deref() {
                        Some(id) => client
                            .delete_permission(&op.content_guid, id)
                            .await
                            .map(|_| None)
                            .map_err(|e| e.to_string()),
                        None => Err("missing permission ID for removal".to_string()),
                    },
                };
                let _ = tx.send(AppEvent::SyncOpComplete { op, result }).await;
            }
            let _ = tx.send(AppEvent::SyncApplyFinished).await;
        });
    }

    fn handle_sync_op_complete(&mut self, op: SyncOp, result: Result<Option<String>, String>) {
        let mut failed_this = false;
        match result {
            Ok(permission_id) => match op.kind {
                SyncOpKind::Add => {
                    if let Some(id) = permission_id {
                        self.store.set_managed(
                            &op.content_guid,
                            ManagedPermission {
                                permission_id: id,
                                principal_guid: op.principal_guid.clone(),
                                role: op.role.clone(),
                            },
                        );
                    } else {
                        failed_this = true;
                        self.sync_error_messages.push(format!(
                            "{}: server did not return a permission ID",
                            op.principal_label
                        ));
                    }
                }
                SyncOpKind::Update => {
                    let id = permission_id.or_else(|| op.permission_id.clone());
                    if let Some(id) = id {
                        self.store.set_managed(
                            &op.content_guid,
                            ManagedPermission {
                                permission_id: id,
                                principal_guid: op.principal_guid.clone(),
                                role: op.role.clone(),
                            },
                        );
                    } else {
                        failed_this = true;
                        self.sync_error_messages.push(format!(
                            "{}: server did not return a permission ID",
                            op.principal_label
                        ));
                    }
                }
                SyncOpKind::Remove => {
                    if let Some(id) = op.permission_id.as_deref() {
                        self.store.remove_managed_by_id(&op.content_guid, id);
                    } else {
                        failed_this = true;
                        self.sync_error_messages
                            .push(format!("{}: missing permission ID", op.principal_label));
                    }
                }
            },
            Err(e) => {
                failed_this = true;
                self.sync_error_messages
                    .push(format!("{}: {}", op.principal_label, e));
            }
        }

        if failed_this {
            self.sync_failed.insert(op.content_guid.clone());
        }

        if let Some(SyncState::Applying {
            total,
            done,
            failed,
            ..
        }) = &mut self.sync_state
        {
            *done += 1;
            if failed_this {
                *failed += 1;
            }
            let progress = format!("{}/{}", *done, *total);
            self.save_store();
            self.set_status(
                format!("Applying changes… ({})", progress),
                StatusLevel::Info,
            );
        }
    }

    fn handle_sync_apply_finished(&mut self) {
        let Some(SyncState::Applying { plan, failed, .. }) = self.sync_state.take() else {
            return;
        };

        for app in &plan.apps {
            if !self.sync_failed.contains(&app.content_guid) && !app.has_conflicts() {
                self.store.clear_dirty(&app.content_guid);
            }
        }
        self.save_store();

        let totals = plan.totals();
        let mut message = format!(
            "Sync complete: +{} ~{} -{} across {} app(s)",
            totals.adds, totals.updates, totals.removes, totals.apps_with_changes
        );
        if failed > 0 {
            message.push_str(&format!(" — {} failed", failed));
        }
        if totals.conflicts > 0 {
            message.push_str(&format!(
                " — {} conflict(s) left untouched",
                totals.conflicts
            ));
        }
        if totals.errors > 0 {
            message.push_str(&format!(
                " — {} app(s) could not be inspected",
                totals.errors
            ));
        }
        let level = if failed == 0 && totals.conflicts == 0 && totals.errors == 0 {
            StatusLevel::Success
        } else {
            StatusLevel::Error
        };
        self.set_status_long(message.clone(), level);
        if !self.sync_error_messages.is_empty() {
            self.set_status_long(
                format!(
                    "{} — first error: {}",
                    message,
                    self.sync_error_messages
                        .first()
                        .cloned()
                        .unwrap_or_default()
                ),
                level,
            );
        }
        self.sync_failed.clear();
        self.sync_error_messages.clear();
    }

    // -----------------------------------------------------------------
    // Key handling
    // -----------------------------------------------------------------

    pub fn handle_crossterm_event(&mut self, event: Event) {
        if let Event::Key(key) = event {
            if key.kind == KeyEventKind::Press {
                self.handle_key(key);
            }
        }
    }

    fn handle_key(&mut self, key: KeyEvent) {
        if let Some(state) = &self.sync_state {
            match state {
                SyncState::Planning => {
                    if key.code == KeyCode::Esc {
                        self.sync_generation += 1;
                        self.sync_state = None;
                        self.set_status("Sync cancelled.".into(), StatusLevel::Info);
                    }
                    return;
                }
                SyncState::Revalidating(_) => {
                    if key.code == KeyCode::Esc {
                        self.sync_generation += 1;
                        self.sync_state = None;
                        self.set_status(
                            "Apply cancelled — no changes applied.".into(),
                            StatusLevel::Info,
                        );
                    }
                    return;
                }
                SyncState::Ready(_) => {
                    match key.code {
                        KeyCode::Enter | KeyCode::Char('y') => self.request_apply(),
                        KeyCode::Esc | KeyCode::Char('n') => {
                            self.sync_state = None;
                            self.set_status(
                                "Sync cancelled — no changes applied.".into(),
                                StatusLevel::Info,
                            );
                        }
                        _ => {}
                    }
                    return;
                }
                SyncState::Applying { .. } => return,
            }
        }

        if self.confirm.is_some() {
            let requires_public_phrase = self
                .confirm
                .as_ref()
                .map(|action| {
                    matches!(
                        action,
                        PendingAction::SetAccessType { new, .. } if new == "all"
                    )
                })
                .unwrap_or(false);

            if requires_public_phrase {
                match key.code {
                    KeyCode::Esc => {
                        self.confirm = None;
                        self.confirm_typed.clear();
                    }
                    KeyCode::Backspace => {
                        self.confirm_typed.pop();
                    }
                    KeyCode::Char(c) => {
                        self.confirm_typed.push(c);
                    }
                    KeyCode::Enter => {
                        if self.confirm_typed.eq_ignore_ascii_case("public") {
                            self.execute_pending_action();
                        } else {
                            self.set_status(
                                "Type public and press Enter to confirm public access".into(),
                                StatusLevel::Error,
                            );
                        }
                    }
                    _ => {}
                }
            } else {
                match key.code {
                    KeyCode::Enter | KeyCode::Char('y') => self.execute_pending_action(),
                    KeyCode::Esc | KeyCode::Char('n') => {
                        self.confirm = None;
                        self.confirm_typed.clear();
                    }
                    _ => {}
                }
            }
            return;
        }

        if self.permissions_popup.is_some() {
            self.permissions_popup = None;
            return;
        }

        if self.picker.is_some() {
            self.handle_picker_key(key);
            return;
        }

        if self.role_picker.is_some() {
            self.handle_role_picker_key(key);
            return;
        }

        if self.access_picker.is_some() {
            self.handle_access_picker_key(key);
            return;
        }

        if self.name_input.is_some() {
            self.handle_name_input_key(key);
            return;
        }

        if self.settings_editing {
            self.handle_settings_edit_key(key);
            return;
        }

        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('c') => {
                    self.should_quit = true;
                    return;
                }
                KeyCode::Char('p') => {
                    self.trigger_refresh();
                    return;
                }
                KeyCode::Char('u') => {
                    self.trigger_sync();
                    return;
                }
                _ => {}
            }
        }

        if key.code == KeyCode::Tab && !self.filter_editing {
            self.sidebar_focused = !self.sidebar_focused;
            return;
        }

        if key.code == KeyCode::Char('q') && !self.filter_editing {
            self.should_quit = true;
            return;
        }

        if self.sidebar_focused {
            self.handle_sidebar_key(key);
        } else {
            self.handle_content_key(key);
        }
    }

    fn handle_sidebar_key(&mut self, key: KeyEvent) {
        let current = self.page.index();
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                if current > 0 {
                    self.page = Page::from_index(current - 1);
                    self.clear_filter();
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if current < 3 {
                    self.page = Page::from_index(current + 1);
                    self.clear_filter();
                }
            }
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
                self.sidebar_focused = false;
            }
            KeyCode::Char('g') => {
                self.page = Page::Users;
                self.clear_filter();
            }
            KeyCode::Char('G') => {
                self.page = Page::Settings;
                self.clear_filter();
            }
            _ => {}
        }
    }

    fn clear_filter(&mut self) {
        self.filter_query.clear();
        self.filter_editing = false;
        self.current_cursor_mut().sub_selected = None;
    }

    fn handle_content_key(&mut self, key: KeyEvent) {
        if self.filter_editing {
            self.handle_filter_key(key);
            return;
        }

        if key.code == KeyCode::Char('f') || key.code == KeyCode::Char('/') {
            if self.page != Page::Settings {
                self.filter_editing = true;
            }
            return;
        }
        if key.code == KeyCode::Char('F') {
            self.clear_filter();
            self.clamp_cursors();
            return;
        }

        if !self.filter_query.is_empty() {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    let count = self.filtered_count();
                    if count > 0 {
                        let selected = self.current_cursor().selected;
                        let cursor = self.current_cursor_mut();
                        cursor.selected = selected.saturating_sub(1);
                        cursor.sub_selected = None;
                    }
                    return;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    let count = self.filtered_count();
                    if count > 0 {
                        let selected = self.current_cursor().selected;
                        let cursor = self.current_cursor_mut();
                        cursor.selected = (selected + 1).min(count - 1);
                        cursor.sub_selected = None;
                    }
                    return;
                }
                _ => {}
            }
        }

        match self.page {
            Page::Users => self.handle_users_key(key),
            Page::Groups => self.handle_groups_key(key),
            Page::Applications => self.handle_applications_key(key),
            Page::Settings => self.handle_settings_key(key),
        }
    }

    fn handle_filter_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Enter => {
                self.filter_editing = false;
            }
            KeyCode::Backspace => {
                self.filter_query.pop();
                self.current_cursor_mut().selected = 0;
                self.current_cursor_mut().sub_selected = None;
                self.clamp_cursors();
            }
            KeyCode::Char(c) => {
                self.filter_query.push(c);
                self.current_cursor_mut().selected = 0;
                self.current_cursor_mut().sub_selected = None;
                self.clamp_cursors();
            }
            _ => {}
        }
    }

    fn handle_users_key(&mut self, key: KeyEvent) {
        let visible = self.visible_user_indices();
        let counts: Vec<usize> = visible
            .iter()
            .map(|&i| {
                let guid = &self.users[i].guid;
                if self.expanded_users.contains(guid) {
                    self.user_child_count(guid)
                } else {
                    0
                }
            })
            .collect();

        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                nav_up(&mut self.users_cursor, &counts);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                nav_down(&mut self.users_cursor, &counts);
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if self.users_cursor.sub_selected.is_none() {
                    if let Some(user) = self.selected_user() {
                        let guid = user.guid.clone();
                        if self.expanded_users.contains(&guid) {
                            self.expanded_users.remove(&guid);
                            self.users_cursor.sub_selected = None;
                        } else {
                            self.expanded_users.insert(guid);
                        }
                    }
                }
            }
            KeyCode::Char('a') => {
                self.open_group_picker_for_user();
            }
            KeyCode::Char('d') => {
                if self.users_cursor.sub_selected.is_some() {
                    self.confirm_remove_group_member();
                } else {
                    self.set_status(
                        "Select a local group row to remove a membership".into(),
                        StatusLevel::Info,
                    );
                }
            }
            KeyCode::Char('g') => {
                self.users_cursor.selected = 0;
                self.users_cursor.sub_selected = None;
            }
            KeyCode::Char('G') => {
                self.users_cursor.selected = counts.len().saturating_sub(1);
                self.users_cursor.sub_selected = None;
            }
            KeyCode::Left | KeyCode::Esc | KeyCode::Char('h') => {
                self.sidebar_focused = true;
            }
            _ => {}
        }
    }

    fn handle_groups_key(&mut self, key: KeyEvent) {
        let visible = self.visible_group_indices();
        let counts: Vec<usize> = visible
            .iter()
            .map(|&i| {
                let group = &self.store.groups[i];
                if self.expanded_groups.contains(&group.id) {
                    group.members.len()
                } else {
                    0
                }
            })
            .collect();

        match key.code {
            KeyCode::Up | KeyCode::Char('k') => nav_up(&mut self.groups_cursor, &counts),
            KeyCode::Down | KeyCode::Char('j') => nav_down(&mut self.groups_cursor, &counts),
            KeyCode::Enter | KeyCode::Char(' ') => {
                if self.groups_cursor.sub_selected.is_none() {
                    if let Some(group) = self.selected_group() {
                        let id = group.id.clone();
                        if self.expanded_groups.contains(&id) {
                            self.expanded_groups.remove(&id);
                            self.groups_cursor.sub_selected = None;
                        } else {
                            self.expanded_groups.insert(id);
                        }
                    }
                }
            }
            KeyCode::Char('n') => {
                self.name_input = Some(NameInputState {
                    kind: NameInputKind::NewGroup,
                    buffer: String::new(),
                });
            }
            KeyCode::Char('r') => {
                if let Some(group) = self.selected_group() {
                    self.name_input = Some(NameInputState {
                        kind: NameInputKind::RenameGroup(group.id.clone()),
                        buffer: group.name.clone(),
                    });
                }
            }
            KeyCode::Char('a') => {
                self.open_user_picker_for_group();
            }
            KeyCode::Char('d') => {
                if self.groups_cursor.sub_selected.is_some() {
                    self.confirm_remove_group_member_by_group();
                } else {
                    self.confirm_delete_group();
                }
            }
            KeyCode::Char('g') => {
                self.groups_cursor.selected = 0;
                self.groups_cursor.sub_selected = None;
            }
            KeyCode::Char('G') => {
                self.groups_cursor.selected = counts.len().saturating_sub(1);
                self.groups_cursor.sub_selected = None;
            }
            KeyCode::Left | KeyCode::Esc | KeyCode::Char('h') => {
                self.sidebar_focused = true;
            }
            _ => {}
        }
    }

    fn confirm_remove_group_member_by_group(&mut self) {
        let (group_id, group_name, user_guid, user_label) = {
            let Some(group) = self.selected_group() else {
                return;
            };
            let Some(user_guid) = self.selected_member_for_group() else {
                return;
            };
            (
                group.id.clone(),
                group.name.clone(),
                user_guid.clone(),
                self.user_label(&user_guid),
            )
        };
        let affected_apps = self.store.apps_with_group(&group_id).len();
        self.set_confirm(PendingAction::RemoveGroupMember {
            group_id,
            group_name,
            user_guid,
            user_label,
            affected_apps,
        });
    }

    fn handle_applications_key(&mut self, key: KeyEvent) {
        let visible = self.visible_app_indices();
        let counts: Vec<usize> = visible
            .iter()
            .map(|&i| {
                let guid = &self.apps[i].item.guid;
                if self.expanded_apps.contains(guid) {
                    self.assignment_views(guid).len()
                } else {
                    0
                }
            })
            .collect();

        match key.code {
            KeyCode::Up | KeyCode::Char('k') => nav_up(&mut self.apps_cursor, &counts),
            KeyCode::Down | KeyCode::Char('j') => nav_down(&mut self.apps_cursor, &counts),
            KeyCode::Enter | KeyCode::Char(' ') => {
                if self.apps_cursor.sub_selected.is_some() {
                    self.open_role_picker_for_selected_assignment();
                } else if let Some(app) = self.selected_app() {
                    let guid = app.item.guid.clone();
                    if self.expanded_apps.contains(&guid) {
                        self.expanded_apps.remove(&guid);
                        self.apps_cursor.sub_selected = None;
                    } else {
                        self.expanded_apps.insert(guid);
                    }
                }
            }
            KeyCode::Char('a') => {
                self.open_principal_picker_for_app();
            }
            KeyCode::Char('r') => {
                if self.apps_cursor.sub_selected.is_some() {
                    self.open_role_picker_for_selected_assignment();
                } else {
                    self.set_status(
                        "Select an assignment row to change its role".into(),
                        StatusLevel::Info,
                    );
                }
            }
            KeyCode::Char('d') => {
                if self.apps_cursor.sub_selected.is_some() {
                    self.confirm_remove_assignment();
                } else {
                    self.set_status(
                        "Select an assignment row to remove it".into(),
                        StatusLevel::Info,
                    );
                }
            }
            KeyCode::Char('t') => {
                self.open_access_picker();
            }
            KeyCode::Char('p') => {
                self.open_permissions_popup();
            }
            KeyCode::Char('g') => {
                self.apps_cursor.selected = 0;
                self.apps_cursor.sub_selected = None;
            }
            KeyCode::Char('G') => {
                self.apps_cursor.selected = counts.len().saturating_sub(1);
                self.apps_cursor.sub_selected = None;
            }
            KeyCode::Left | KeyCode::Esc | KeyCode::Char('h') => {
                self.sidebar_focused = true;
            }
            _ => {}
        }
    }

    fn handle_picker_key(&mut self, key: KeyEvent) {
        let count = self.picker_filtered_items().len();
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Esc => {
                self.picker = None;
            }
            KeyCode::Enter => {
                if count > 0 {
                    self.select_picker_item();
                }
            }
            KeyCode::Up => {
                if count > 0 && picker.selected > 0 {
                    picker.selected -= 1;
                }
            }
            KeyCode::Down => {
                if count > 0 && picker.selected + 1 < count {
                    picker.selected += 1;
                }
            }
            KeyCode::Backspace => {
                picker.query.pop();
                picker.selected = 0;
            }
            KeyCode::Char(c) => {
                picker.query.push(c);
                picker.selected = 0;
            }
            _ => {}
        }
    }

    fn handle_role_picker_key(&mut self, key: KeyEvent) {
        let Some(picker) = self.role_picker.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Esc => {
                self.role_picker = None;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if picker.selected > 0 {
                    picker.selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if picker.selected + 1 < ROLE_OPTIONS.len() {
                    picker.selected += 1;
                }
            }
            KeyCode::Enter => {
                let state = self.role_picker.take().unwrap();
                let role = ROLE_OPTIONS[state.selected];
                if state.current_role.as_deref() == Some(role) {
                    self.set_status(
                        format!(
                            "{} already has the {} role on {}",
                            state.principal_label, role, state.content_label
                        ),
                        StatusLevel::Info,
                    );
                    return;
                }
                let changed = self.store.upsert_assignment(
                    &state.content_guid,
                    state.principal.clone(),
                    role,
                );
                if changed {
                    self.save_store();
                    self.select_app_assignment(&state.content_guid, &state.principal);
                    let mut message = format!(
                        "Assigned {} as {} on {} — pending sync",
                        state.principal_label, role, state.content_label
                    );
                    if let Some(app) = self.app_by_guid(&state.content_guid) {
                        if app.item.access_type() != "acl" {
                            message.push_str(
                                ". ⚠ Access is not restricted to specific users; the ACL is inactive",
                            );
                        }
                    }
                    self.set_status(message, StatusLevel::Success);
                }
            }
            _ => {}
        }
    }

    fn handle_access_picker_key(&mut self, key: KeyEvent) {
        let Some(picker) = self.access_picker.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Esc => {
                self.access_picker = None;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if picker.selected > 0 {
                    picker.selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if picker.selected + 1 < ACCESS_OPTIONS.len() {
                    picker.selected += 1;
                }
            }
            KeyCode::Enter => {
                let state = self.access_picker.take().unwrap();
                let (new, _, _) = ACCESS_OPTIONS[state.selected];
                if new == state.current {
                    self.set_status("Access type unchanged".into(), StatusLevel::Info);
                    return;
                }
                self.set_confirm(PendingAction::SetAccessType {
                    content_guid: state.content_guid,
                    content_label: state.content_label,
                    old: state.current,
                    new: new.to_string(),
                });
            }
            _ => {}
        }
    }

    fn handle_name_input_key(&mut self, key: KeyEvent) {
        let Some(input) = self.name_input.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Esc => {
                self.name_input = None;
            }
            KeyCode::Enter => {
                let state = self.name_input.take().unwrap();
                let name = state.buffer.trim().to_string();
                match state.kind {
                    NameInputKind::NewGroup => match self.store.create_group(&name) {
                        Ok(id) => {
                            self.save_store();
                            self.select_group_by_id(&id);
                            self.clamp_cursors();
                            self.set_status(
                                format!("Created #{} — press a to add members", name),
                                StatusLevel::Success,
                            );
                        }
                        Err(e) => self.set_status(e, StatusLevel::Error),
                    },
                    NameInputKind::RenameGroup(id) => match self.store.rename_group(&id, &name) {
                        Ok(()) => {
                            self.save_store();
                            self.select_group_by_id(&id);
                            self.set_status(
                                format!("Renamed group to #{}", name),
                                StatusLevel::Success,
                            );
                        }
                        Err(e) => self.set_status(e, StatusLevel::Error),
                    },
                }
            }
            KeyCode::Backspace => {
                input.buffer.pop();
            }
            KeyCode::Char(c) => {
                input.buffer.push(c);
            }
            _ => {}
        }
    }

    fn handle_settings_edit_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.settings_editing = false;
                self.settings_edit_buffer.clear();
            }
            KeyCode::Enter => self.commit_settings_edit(),
            KeyCode::Backspace => {
                self.settings_edit_buffer.pop();
            }
            KeyCode::Char(c) => {
                self.settings_edit_buffer.push(c);
            }
            _ => {}
        }
    }

    fn handle_settings_key(&mut self, key: KeyEvent) {
        const FIELD_COUNT: usize = 4;
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                if self.settings_selected > 0 {
                    self.settings_selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.settings_selected + 1 < FIELD_COUNT {
                    self.settings_selected += 1;
                }
            }
            KeyCode::Enter | KeyCode::Char('e') => {
                if self.settings_selected == 3 {
                    self.config.theme = self.config.theme.next();
                    self.palette = Palette::new(self.config.theme.clone());
                    self.save_config();
                    self.set_status(
                        format!("Theme set to {}", self.config.theme.label()),
                        StatusLevel::Success,
                    );
                } else {
                    self.settings_edit_buffer = self.settings_field_value(self.settings_selected);
                    self.settings_editing = true;
                }
            }
            KeyCode::Char('g') => {
                self.settings_selected = 0;
            }
            KeyCode::Char('G') => {
                self.settings_selected = FIELD_COUNT - 1;
            }
            KeyCode::Left | KeyCode::Esc | KeyCode::Char('h') => {
                self.sidebar_focused = true;
            }
            _ => {}
        }
    }

    pub fn settings_field_value(&self, index: usize) -> String {
        match index {
            0 => self.config.server_url.clone(),
            1 => self.config.api_key.clone(),
            2 => self.config.access_path.clone(),
            3 => self.config.theme.label().to_string(),
            _ => String::new(),
        }
    }

    fn commit_settings_edit(&mut self) {
        let field = self.settings_selected;
        let value = self.settings_edit_buffer.trim().to_string();
        let mut changed = false;
        let mut loaded_new_access_file = false;

        match field {
            0 => {
                if self.config.server_url != value {
                    self.config.server_url = value;
                    changed = true;
                    self.clear_loaded_data();
                }
            }
            1 => {
                if self.config.api_key != value {
                    self.config.api_key = value;
                    changed = true;
                    self.clear_loaded_data();
                }
            }
            2 => {
                let path = if value.is_empty() {
                    LocalStore::default_path()
                } else {
                    expand_tilde(&value)
                };
                match LocalStore::load(&path) {
                    Ok(mut store) => {
                        let new_path = if value.is_empty() {
                            default_access_path()
                        } else {
                            value.clone()
                        };
                        if store.server_url.trim().is_empty()
                            && !self.config.server_url.trim().is_empty()
                        {
                            store.server_url = self.config.server_url.trim().to_string();
                        }
                        if self.config.access_path != new_path
                            || self.store.server_url != store.server_url
                        {
                            changed = true;
                        }
                        self.config.access_path = new_path;
                        self.store = store;
                        self.clear_loaded_data();
                        loaded_new_access_file = true;
                    }
                    Err(e) => {
                        self.settings_editing = false;
                        self.settings_edit_buffer.clear();
                        self.set_status(
                            format!("Could not load access file: {}", e),
                            StatusLevel::Error,
                        );
                        return;
                    }
                }
            }
            _ => {}
        }

        self.settings_editing = false;
        self.settings_edit_buffer.clear();
        self.save_config();
        self.refresh_server_consistency();
        if let Some((stored, configured)) = &self.server_mismatch {
            self.set_status(
                format!(
                    "Access file belongs to {} but the configured server is {}. Change the access file path.",
                    stored, configured
                ),
                StatusLevel::Error,
            );
        } else if loaded_new_access_file {
            self.save_store();
            self.set_status("Access file loaded".into(), StatusLevel::Success);
        } else if changed {
            self.set_status(
                "Settings saved. Press Ctrl+P to load data.".into(),
                StatusLevel::Success,
            );
        } else {
            self.set_status("Settings saved".into(), StatusLevel::Success);
        }
    }

    fn refresh_server_consistency(&mut self) {
        self.server_mismatch = compute_server_mismatch(&self.store, &self.config);
        if self.store.server_url.trim().is_empty() && !self.config.server_url.trim().is_empty() {
            self.store.server_url = self.config.server_url.trim().to_string();
            self.server_mismatch = None;
        }
    }

    fn set_confirm(&mut self, action: PendingAction) {
        self.confirm_typed.clear();
        self.confirm = Some(action);
    }

    fn clear_loaded_data(&mut self) {
        self.users.clear();
        self.apps.clear();
        self.user_labels.clear();
        self.users_load = LoadState::Idle;
        self.apps_load = LoadState::Idle;
        self.users_cursor = Cursor::default();
        self.groups_cursor = Cursor::default();
        self.apps_cursor = Cursor::default();
        self.expanded_users.clear();
        self.expanded_groups.clear();
        self.expanded_apps.clear();
        self.filter_query.clear();
        self.filter_editing = false;
        self.permissions_popup = None;
        self.confirm = None;
        self.confirm_typed.clear();
        self.sync_state = None;
        self.sync_generation += 1;
        self.pending_fetches = 0;
    }
}

// ---------------------------------------------------------------------
// Free helpers
// ---------------------------------------------------------------------

fn compute_server_mismatch(store: &LocalStore, config: &Config) -> Option<(String, String)> {
    let stored = normalize_server_url(&store.server_url);
    let configured = normalize_server_url(&config.server_url);
    if stored.is_empty() || configured.is_empty() || stored == configured {
        None
    } else {
        Some((store.server_url.clone(), config.server_url.clone()))
    }
}

fn pending_suffix(apps: usize) -> String {
    if apps == 0 {
        "no assigned apps affected".to_string()
    } else if apps == 1 {
        "1 app pending sync".to_string()
    } else {
        format!("{} apps pending sync", apps)
    }
}

fn clamp_cursor(cursor: &mut Cursor, counts: &[usize]) {
    if counts.is_empty() {
        cursor.selected = 0;
        cursor.sub_selected = None;
        return;
    }
    cursor.selected = cursor.selected.min(counts.len() - 1);
    let child_count = counts[cursor.selected];
    cursor.sub_selected = match cursor.sub_selected {
        _ if child_count == 0 => None,
        Some(sub) => Some(sub.min(child_count - 1)),
        None => None,
    };
}

fn nav_down(cursor: &mut Cursor, counts: &[usize]) {
    if counts.is_empty() {
        cursor.selected = 0;
        cursor.sub_selected = None;
        return;
    }
    match cursor.sub_selected {
        Some(sub) => {
            let count = counts[cursor.selected];
            if sub + 1 < count {
                cursor.sub_selected = Some(sub + 1);
            } else if cursor.selected + 1 < counts.len() {
                cursor.selected += 1;
                cursor.sub_selected = None;
            }
        }
        None => {
            let count = counts[cursor.selected];
            if count > 0 {
                cursor.sub_selected = Some(0);
            } else if cursor.selected + 1 < counts.len() {
                cursor.selected += 1;
            }
        }
    }
}

fn nav_up(cursor: &mut Cursor, counts: &[usize]) {
    if counts.is_empty() {
        cursor.selected = 0;
        cursor.sub_selected = None;
        return;
    }
    match cursor.sub_selected {
        Some(0) => cursor.sub_selected = None,
        Some(sub) => cursor.sub_selected = Some(sub - 1),
        None => {
            if cursor.selected > 0 {
                cursor.selected -= 1;
                let count = counts[cursor.selected];
                if count > 0 {
                    cursor.sub_selected = Some(count - 1);
                }
            }
        }
    }
}

fn flat_index(rows: &[(String, usize, bool)], cursor: &Cursor) -> usize {
    let mut flat = 0;
    for (index, (_, child_count, expanded)) in rows.iter().enumerate() {
        if index == cursor.selected {
            return match cursor.sub_selected {
                Some(sub) if *child_count > 0 => flat + 1 + sub.min(child_count - 1),
                _ => flat,
            };
        }
        flat += 1;
        if *expanded {
            flat += (*child_count).max(1);
        }
    }
    0
}

/// Compare the actionable parts of two plans. Released ledger entries are
/// intentionally ignored: they do not touch Connect and are safe to apply from
/// either plan.
fn plans_equivalent(a: &SyncPlan, b: &SyncPlan) -> bool {
    type OpSignature = (String, u8, Option<String>, String, String);
    type ConflictSignature = (String, String, u8, Option<String>, Option<String>);

    fn op_signature(plan: &SyncPlan) -> Vec<OpSignature> {
        let mut ops = Vec::new();
        for app in &plan.apps {
            for op in app
                .adds
                .iter()
                .chain(app.updates.iter())
                .chain(app.removes.iter())
            {
                let kind = match op.kind {
                    SyncOpKind::Add => 0,
                    SyncOpKind::Update => 1,
                    SyncOpKind::Remove => 2,
                };
                ops.push((
                    op.content_guid.clone(),
                    kind,
                    op.permission_id.clone(),
                    op.principal_guid.clone(),
                    op.role.clone(),
                ));
            }
        }
        ops.sort();
        ops
    }

    fn conflict_signature(plan: &SyncPlan) -> Vec<ConflictSignature> {
        let mut conflicts = Vec::new();
        for app in &plan.apps {
            for conflict in &app.conflicts {
                let kind = match conflict.kind {
                    ConflictKind::ExternalRoleLower => 0,
                    ConflictKind::ManagedRoleChanged => 1,
                    ConflictKind::MissingUser => 2,
                };
                conflicts.push((
                    conflict.content_guid.clone(),
                    conflict.principal_guid.clone(),
                    kind,
                    conflict.current_role.clone(),
                    conflict.desired_role.clone(),
                ));
            }
        }
        conflicts.sort();
        conflicts
    }

    fn error_signature(plan: &SyncPlan) -> Vec<(String, String)> {
        let mut errors = plan
            .errors
            .iter()
            .map(|error| (error.content_guid.clone(), error.message.clone()))
            .collect::<Vec<_>>();
        errors.sort();
        errors
    }

    op_signature(a) == op_signature(b)
        && conflict_signature(a) == conflict_signature(b)
        && error_signature(a) == error_signature(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn user(guid: &str, username: &str) -> User {
        User {
            guid: guid.into(),
            username: username.into(),
            first_name: username.into(),
            last_name: "User".into(),
            email: format!("{}@example.com", username),
            user_role: "publisher".into(),
            locked: false,
            confirmed: true,
            active_time: None,
        }
    }

    fn content(guid: &str, title: &str, access: &str) -> ContentItem {
        ContentItem {
            guid: guid.into(),
            name: title.to_lowercase().replace(' ', "-"),
            title: Some(title.into()),
            access_type: Some(access.into()),
            archived: false,
            owner_guid: Some("u1".into()),
            app_role: Some("owner".into()),
            content_category: None,
            dashboard_url: None,
        }
    }

    fn config_with_temp_access(dir: &tempfile::TempDir) -> Config {
        Config {
            access_path: dir.path().join("access.json").display().to_string(),
            ..Config::default()
        }
    }

    fn app_with(
        dir: &tempfile::TempDir,
        users: Vec<User>,
        apps: Vec<ContentItem>,
        configure_store: impl FnOnce(&mut LocalStore),
    ) -> App {
        let config = config_with_temp_access(dir);
        let mut store = LocalStore::default();
        configure_store(&mut store);
        let mut app = App::with_state(config, store, users, apps);
        app.config_path = dir.path().join("config.toml");
        app
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn navigation_enters_expanded_user_groups_and_skips_collapsed() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice"), user("u2", "bob")],
            vec![],
            |store| {
                let g = store.create_group("Analysts").unwrap();
                store.add_member(&g, "u1");
            },
        );
        app.sidebar_focused = false;
        app.expanded_users.insert("u1".into());

        press(&mut app, KeyCode::Down);
        assert_eq!(app.users_cursor.selected, 0);
        assert_eq!(app.users_cursor.sub_selected, Some(0));

        press(&mut app, KeyCode::Down);
        assert_eq!(app.users_cursor.selected, 1);
        assert_eq!(app.users_cursor.sub_selected, None);
    }

    #[test]
    fn navigation_skips_collapsed_users_children() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice"), user("u2", "bob")],
            vec![],
            |store| {
                let g = store.create_group("Analysts").unwrap();
                store.add_member(&g, "u1");
            },
        );
        app.sidebar_focused = false;
        press(&mut app, KeyCode::Down);
        assert_eq!(app.users_cursor.selected, 1);
        assert_eq!(app.users_cursor.sub_selected, None);
    }

    #[test]
    fn navigation_enters_and_leaves_group_members() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice"), user("u2", "bob")],
            vec![],
            |store| {
                let g = store.create_group("Analysts").unwrap();
                store.add_member(&g, "u1");
                store.add_member(&g, "u2");
            },
        );
        app.page = Page::Groups;
        app.sidebar_focused = false;
        app.expanded_groups
            .insert(app.store.group_by_name("Analysts").unwrap().id.clone());

        press(&mut app, KeyCode::Down);
        assert_eq!(app.groups_cursor.sub_selected, Some(0));
        press(&mut app, KeyCode::Down);
        assert_eq!(app.groups_cursor.sub_selected, Some(1));
        press(&mut app, KeyCode::Up);
        assert_eq!(app.groups_cursor.sub_selected, Some(0));
        press(&mut app, KeyCode::Up);
        assert_eq!(app.groups_cursor.sub_selected, None);
    }

    #[test]
    fn create_group_through_name_input_selects_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(&dir, vec![], vec![], |_| {});
        app.page = Page::Groups;
        app.sidebar_focused = false;

        press(&mut app, KeyCode::Char('n'));
        for c in "Analysts".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);

        assert!(app.name_input.is_none());
        assert!(app.store.group_by_name("Analysts").is_some());
        assert_eq!(app.groups_cursor.selected, 0);
    }

    #[test]
    fn rename_group_through_name_input() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(&dir, vec![], vec![], |store| {
            store.create_group("Old").unwrap();
        });
        app.page = Page::Groups;
        app.sidebar_focused = false;

        press(&mut app, KeyCode::Char('r'));
        for _ in 0..3 {
            press(&mut app, KeyCode::Backspace);
        }
        for c in "New".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);

        assert!(app.store.group_by_name("New").is_some());
        assert!(app.store.group_by_name("Old").is_none());
    }

    #[test]
    fn add_group_member_picker_excludes_existing_members_and_marks_dirty() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice"), user("u2", "bob")],
            vec![content("c1", "Sales", "acl")],
            |store| {
                let g = store.create_group("Analysts").unwrap();
                store.add_member(&g, "u1");
                store.upsert_assignment("c1", Principal::group(&g), "viewer");
                store.clear_dirty("c1");
            },
        );
        app.page = Page::Groups;
        app.sidebar_focused = false;
        press(&mut app, KeyCode::Char('a'));

        let picker = app.picker.as_ref().unwrap();
        assert_eq!(picker.candidates.len(), 1);
        assert_eq!(picker.candidates[0].key, "u2");

        press(&mut app, KeyCode::Enter);
        let g = app.store.group_by_name("Analysts").unwrap();
        assert!(g.members.contains(&"u2".to_string()));
        assert!(app.store.is_dirty("c1"));
    }

    #[test]
    fn picker_typing_accepts_hjkl_and_arrows_navigate() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![
                user("u1", "alice"),
                user("u2", "jane"),
                user("u3", "kaleb"),
                user("u4", "henry"),
                user("u5", "liam"),
            ],
            vec![],
            |store| {
                store.create_group("Analysts").unwrap();
            },
        );
        app.page = Page::Groups;
        app.sidebar_focused = false;
        press(&mut app, KeyCode::Char('a'));

        for c in "hjkl".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        let picker = app.picker.as_ref().unwrap();
        assert_eq!(picker.query, "hjkl");
        assert_eq!(picker.selected, 0);

        for _ in 0..4 {
            press(&mut app, KeyCode::Backspace);
        }
        press(&mut app, KeyCode::Down);
        assert_eq!(app.picker.as_ref().unwrap().selected, 1);
        press(&mut app, KeyCode::Up);
        assert_eq!(app.picker.as_ref().unwrap().selected, 0);

        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.picker.as_ref().unwrap().query, "j");
        assert_eq!(app.picker.as_ref().unwrap().selected, 0);
    }

    #[test]
    fn add_user_to_group_from_users_page_marks_assigned_apps_dirty() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice")],
            vec![content("c1", "Sales", "acl")],
            |store| {
                let g = store.create_group("Analysts").unwrap();
                store.upsert_assignment("c1", Principal::group(&g), "viewer");
                store.clear_dirty("c1");
            },
        );
        app.sidebar_focused = false;
        press(&mut app, KeyCode::Char('a'));
        assert_eq!(app.picker.as_ref().unwrap().candidates.len(), 1);
        press(&mut app, KeyCode::Enter);

        assert!(app
            .store
            .group_by_name("Analysts")
            .unwrap()
            .members
            .contains(&"u1".to_string()));
        assert!(app.store.is_dirty("c1"));
        assert!(app.selected_group_for_user().is_some());
    }

    #[test]
    fn removing_group_member_confirms_and_marks_dirty() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice")],
            vec![content("c1", "Sales", "acl")],
            |store| {
                let g = store.create_group("Analysts").unwrap();
                store.add_member(&g, "u1");
                store.upsert_assignment("c1", Principal::group(&g), "viewer");
                store.clear_dirty("c1");
            },
        );
        app.sidebar_focused = false;
        app.expanded_users.insert("u1".into());
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char('d'));
        assert!(matches!(
            app.confirm,
            Some(PendingAction::RemoveGroupMember {
                affected_apps: 1,
                ..
            })
        ));
        press(&mut app, KeyCode::Enter);

        assert!(app
            .store
            .group_by_name("Analysts")
            .unwrap()
            .members
            .is_empty());
        assert!(app.store.is_dirty("c1"));
    }

    #[test]
    fn delete_group_confirmation_removes_assignments() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice")],
            vec![content("c1", "Sales", "acl")],
            |store| {
                let g = store.create_group("Analysts").unwrap();
                store.add_member(&g, "u1");
                store.upsert_assignment("c1", Principal::group(&g), "viewer");
            },
        );
        app.page = Page::Groups;
        app.sidebar_focused = false;
        press(&mut app, KeyCode::Char('d'));
        assert!(matches!(
            app.confirm,
            Some(PendingAction::DeleteGroup {
                member_count: 1,
                assignment_count: 1,
                ..
            })
        ));
        press(&mut app, KeyCode::Enter);
        assert!(app.store.groups.is_empty());
        assert!(app.store.assignments_for("c1").is_empty());
        assert!(app.store.is_dirty("c1"));
    }

    #[test]
    fn assignment_picker_opens_role_picker_and_creates_assignment() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice")],
            vec![content("c1", "Sales", "acl")],
            |_| {},
        );
        app.page = Page::Applications;
        app.sidebar_focused = false;

        press(&mut app, KeyCode::Char('a'));
        assert!(app.picker.is_some());
        press(&mut app, KeyCode::Enter);
        assert!(app.role_picker.is_some());

        // Move from viewer to owner and confirm.
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);

        assert!(app
            .store
            .find_assignment("c1", &Principal::user("u1"))
            .is_some());
        assert_eq!(
            app.store.assignment_role("c1", &Principal::user("u1")),
            Some("owner")
        );
        assert!(app.store.is_dirty("c1"));
        assert_eq!(app.apps_cursor.sub_selected, Some(0));
    }

    #[test]
    fn role_picker_updates_existing_assignment() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice")],
            vec![content("c1", "Sales", "acl")],
            |store| {
                store.upsert_assignment("c1", Principal::user("u1"), "viewer");
            },
        );
        app.page = Page::Applications;
        app.sidebar_focused = false;
        app.expanded_apps.insert("c1".into());
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert!(app.role_picker.is_some());
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            app.store.assignment_role("c1", &Principal::user("u1")),
            Some("reviewer")
        );
    }

    #[test]
    fn remove_assignment_confirmation_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice")],
            vec![content("c1", "Sales", "acl")],
            |store| {
                store.upsert_assignment("c1", Principal::user("u1"), "viewer");
                store.clear_dirty("c1");
            },
        );
        app.page = Page::Applications;
        app.sidebar_focused = false;
        app.expanded_apps.insert("c1".into());
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char('d'));
        assert!(matches!(
            app.confirm,
            Some(PendingAction::RemoveAssignment {
                affected_users: 1,
                ..
            })
        ));
        press(&mut app, KeyCode::Enter);
        assert!(app.store.assignments_for("c1").is_empty());
        assert!(app.store.is_dirty("c1"));
    }

    #[test]
    fn access_picker_creates_confirmation_with_expected_values() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(&dir, vec![], vec![content("c1", "Sales", "all")], |_| {});
        app.page = Page::Applications;
        app.sidebar_focused = false;
        press(&mut app, KeyCode::Char('t'));
        assert!(app.access_picker.is_some());
        // all -> logged_in -> acl.
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Enter);
        match &app.confirm {
            Some(PendingAction::SetAccessType { old, new, .. }) => {
                assert_eq!(old, "all");
                assert_eq!(new, "acl");
            }
            other => panic!("unexpected pending action: {:?}", other),
        }
    }

    #[test]
    fn public_access_confirmation_requires_typed_phrase() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(&dir, vec![], vec![content("c1", "Sales", "acl")], |_| {});
        app.confirm = Some(PendingAction::SetAccessType {
            content_guid: "c1".into(),
            content_label: "Sales".into(),
            old: "acl".into(),
            new: "all".into(),
        });
        app.confirm_typed = "nope".into();

        press(&mut app, KeyCode::Enter);
        assert!(app.confirm.is_some());
        assert!(app
            .status_message
            .as_ref()
            .map(|(msg, _, _)| msg.contains("Type public"))
            .unwrap_or(false));

        app.confirm_typed.clear();
        for c in "public".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        assert_eq!(app.confirm_typed, "public");

        press(&mut app, KeyCode::Backspace);
        assert_eq!(app.confirm_typed, "publi");

        press(&mut app, KeyCode::Esc);
        assert!(app.confirm.is_none());
        assert!(app.confirm_typed.is_empty());
    }

    #[test]
    fn filter_matches_user_fields_and_app_title() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice"), user("u2", "bob")],
            vec![content("c1", "Sales Dashboard", "acl")],
            |_| {},
        );
        app.filter_query = "alice".into();
        assert_eq!(app.visible_user_indices().len(), 1);
        assert!(app.filter_matches("alice@example.com"));
        assert!(!app.filter_matches("bob"));

        app.page = Page::Applications;
        app.filter_query = "sales".into();
        assert_eq!(app.visible_app_indices().len(), 1);
        assert!(app.filter_matches("Sales Dashboard"));
    }

    #[test]
    fn filter_change_resets_selection_and_clamps() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice"), user("u2", "bob")],
            vec![],
            |_| {},
        );
        app.sidebar_focused = false;
        press(&mut app, KeyCode::Down);
        assert_eq!(app.users_cursor.selected, 1);
        press(&mut app, KeyCode::Char('f'));
        press(&mut app, KeyCode::Char('a'));
        assert_eq!(app.users_cursor.selected, 0);
        press(&mut app, KeyCode::Enter);
        assert!(!app.filter_editing);
    }

    #[test]
    fn clamp_cursor_handles_empty_and_shrinking_lists() {
        let mut cursor = Cursor {
            selected: 5,
            sub_selected: Some(3),
        };
        clamp_cursor(&mut cursor, &[]);
        assert_eq!(cursor.selected, 0);
        assert_eq!(cursor.sub_selected, None);

        let mut cursor = Cursor {
            selected: 1,
            sub_selected: Some(9),
        };
        clamp_cursor(&mut cursor, &[0, 2]);
        assert_eq!(cursor.selected, 1);
        assert_eq!(cursor.sub_selected, Some(1));

        let mut cursor = Cursor {
            selected: 1,
            sub_selected: Some(0),
        };
        clamp_cursor(&mut cursor, &[0, 0]);
        assert_eq!(cursor.sub_selected, None);
    }

    #[test]
    fn flat_index_accounts_for_placeholder_rows() {
        let rows = vec![
            ("a".to_string(), 0usize, true),
            ("b".to_string(), 2usize, true),
            ("c".to_string(), 0usize, false),
        ];
        let cursor = Cursor {
            selected: 1,
            sub_selected: Some(1),
        };
        // row a (1) + placeholder (1) + b (1) + sub 1 (1) = 4
        assert_eq!(flat_index(&rows, &cursor), 4);

        let cursor = Cursor {
            selected: 2,
            sub_selected: None,
        };
        // row a (1) + placeholder (1) + row b (1) + 2 children (2) = 5
        assert_eq!(flat_index(&rows, &cursor), 5);
    }

    #[test]
    fn sync_plan_with_no_changes_clears_dirty() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice")],
            vec![content("c1", "Sales", "acl")],
            |store| {
                store.mark_dirty("c1");
            },
        );
        let input = PlanInput {
            content_guid: "c1".into(),
            content_label: "Sales".into(),
            access_type: "acl".into(),
            owner_guid: Some("u1".into()),
            desired: Default::default(),
            managed: vec![],
            known_users: Some(app.user_labels.clone()),
            user_labels: app.user_labels.clone(),
        };
        let plan = plan_app(&input, &[]);
        app.sync_state = Some(SyncState::Planning);
        app.handle_sync_plan_ready(
            app.sync_generation,
            SyncPlan {
                apps: vec![plan],
                errors: vec![],
            },
            false,
        );
        assert!(app.sync_state.is_none());
        assert!(!app.store.is_dirty("c1"));
    }

    #[test]
    fn sync_plan_with_changes_opens_modal() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice"), user("u2", "bob")],
            vec![content("c1", "Sales", "acl")],
            |store| {
                // The content owner is u1; u2 is a regular user so the plan
                // has a real add operation.
                store.upsert_assignment("c1", Principal::user("u2"), "viewer");
            },
        );
        let (inputs, errors) = app.build_plan_inputs();
        assert_eq!(inputs.len(), 1);
        assert!(errors.is_empty());
        let plan = plan_app(&inputs[0], &[]);
        app.sync_state = Some(SyncState::Planning);
        app.handle_sync_plan_ready(
            app.sync_generation,
            SyncPlan {
                apps: vec![plan],
                errors: vec![],
            },
            false,
        );
        assert!(matches!(app.sync_state, Some(SyncState::Ready(_))));
    }

    fn plan_with_add(role: &str) -> SyncPlan {
        SyncPlan {
            apps: vec![AppPlan {
                content_guid: "c1".into(),
                content_label: "Sales".into(),
                access_type: "acl".into(),
                adds: vec![SyncOp {
                    content_guid: "c1".into(),
                    content_label: "Sales".into(),
                    kind: SyncOpKind::Add,
                    permission_id: None,
                    principal_guid: "u1".into(),
                    principal_label: "@alice".into(),
                    role: role.into(),
                    old_role: None,
                    sources: vec!["Direct".into()],
                }],
                ..AppPlan::default()
            }],
            errors: vec![],
        }
    }

    #[test]
    fn plans_equivalent_compares_operations_and_conflicts() {
        assert!(plans_equivalent(
            &plan_with_add("viewer"),
            &plan_with_add("viewer")
        ));
        assert!(!plans_equivalent(
            &plan_with_add("viewer"),
            &plan_with_add("owner")
        ));

        let mut conflicted = plan_with_add("viewer");
        conflicted.apps[0]
            .conflicts
            .push(crate::sync::SyncConflict {
                content_guid: "c1".into(),
                content_label: "Sales".into(),
                principal_guid: "u1".into(),
                principal_label: "@alice".into(),
                kind: ConflictKind::ExternalRoleLower,
                current_role: Some("owner".into()),
                desired_role: Some("viewer".into()),
            });
        assert!(!plans_equivalent(&plan_with_add("viewer"), &conflicted));
    }

    #[test]
    fn revalidation_with_changed_plan_returns_to_review() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice"), user("u2", "bob")],
            vec![content("c1", "Sales", "acl")],
            |store| {
                store.upsert_assignment("c1", Principal::user("u2"), "viewer");
            },
        );
        let (inputs, _) = app.build_plan_inputs();
        let original = plan_app(&inputs[0], &[]);

        let mut fresh_input = inputs[0].clone();
        fresh_input.desired.get_mut("u2").unwrap().role = "owner".into();
        let fresh = plan_app(&fresh_input, &[]);

        app.sync_state = Some(SyncState::Revalidating(SyncPlan {
            apps: vec![original],
            errors: vec![],
        }));
        let generation = app.sync_generation;
        app.handle_sync_plan_ready(
            generation,
            SyncPlan {
                apps: vec![fresh],
                errors: vec![],
            },
            true,
        );

        assert!(matches!(app.sync_state, Some(SyncState::Ready(_))));
        assert!(app
            .status_message
            .as_ref()
            .map(|(msg, _, _)| msg.contains("changed while you were reviewing"))
            .unwrap_or(false));
    }

    #[test]
    fn sync_op_add_records_managed_permission() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice")],
            vec![content("c1", "Sales", "acl")],
            |_| {},
        );
        app.sync_state = Some(SyncState::Applying {
            plan: SyncPlan::default(),
            total: 1,
            done: 0,
            failed: 0,
        });
        let op = SyncOp {
            content_guid: "c1".into(),
            content_label: "Sales".into(),
            kind: SyncOpKind::Add,
            permission_id: None,
            principal_guid: "u1".into(),
            principal_label: "@alice".into(),
            role: "viewer".into(),
            old_role: None,
            sources: vec!["Direct".into()],
        };
        app.handle_sync_op_complete(op, Ok(Some("42".into())));
        let managed = app.store.managed_for("c1");
        assert_eq!(managed.len(), 1);
        assert_eq!(managed[0].permission_id, "42");
        assert_eq!(managed[0].role, "viewer");
    }

    #[test]
    fn sync_op_failure_keeps_dirty_after_finish() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice")],
            vec![content("c1", "Sales", "acl")],
            |store| {
                store.upsert_assignment("c1", Principal::user("u1"), "viewer");
            },
        );
        let (inputs, _) = app.build_plan_inputs();
        let plan = SyncPlan {
            apps: vec![plan_app(&inputs[0], &[])],
            errors: vec![],
        };
        app.sync_state = Some(SyncState::Applying {
            plan,
            total: 1,
            done: 0,
            failed: 0,
        });
        let op = SyncOp {
            content_guid: "c1".into(),
            content_label: "Sales".into(),
            kind: SyncOpKind::Add,
            permission_id: None,
            principal_guid: "u1".into(),
            principal_label: "@alice".into(),
            role: "viewer".into(),
            old_role: None,
            sources: vec!["Direct".into()],
        };
        app.handle_sync_op_complete(op, Err("boom".into()));
        app.handle_sync_apply_finished();
        assert!(app.sync_state.is_none());
        assert!(app.store.is_dirty("c1"));
    }

    #[test]
    fn sync_apply_success_clears_dirty() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice")],
            vec![content("c1", "Sales", "acl")],
            |store| {
                store.upsert_assignment("c1", Principal::user("u1"), "viewer");
            },
        );
        let (inputs, _) = app.build_plan_inputs();
        let plan = SyncPlan {
            apps: vec![plan_app(&inputs[0], &[])],
            errors: vec![],
        };
        app.sync_state = Some(SyncState::Applying {
            plan,
            total: 1,
            done: 0,
            failed: 0,
        });
        let op = SyncOp {
            content_guid: "c1".into(),
            content_label: "Sales".into(),
            kind: SyncOpKind::Add,
            permission_id: None,
            principal_guid: "u1".into(),
            principal_label: "@alice".into(),
            role: "viewer".into(),
            old_role: None,
            sources: vec!["Direct".into()],
        };
        app.handle_sync_op_complete(op, Ok(Some("42".into())));
        app.handle_sync_apply_finished();
        assert!(app.sync_state.is_none());
        assert!(!app.store.is_dirty("c1"));
    }

    #[tokio::test]
    async fn startup_always_refreshes_when_configured() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            server_url: "http://127.0.0.1:9".into(),
            api_key: "key".into(),
            last_refresh: Some(Utc::now().to_rfc3339()),
            ..config_with_temp_access(&dir)
        };
        let mut app = App::with_state(config, LocalStore::default(), vec![], vec![]);
        app.config_path = dir.path().join("config.toml");
        app.load_on_startup();
        assert!(matches!(app.users_load, LoadState::Loading));
        assert!(matches!(app.apps_load, LoadState::Loading));
        assert_eq!(app.pending_fetches, 2);
    }

    #[test]
    fn server_mismatch_blocks_sync() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            server_url: "https://b.example.com".into(),
            ..config_with_temp_access(&dir)
        };
        let store = LocalStore {
            server_url: "https://a.example.com".into(),
            ..LocalStore::default()
        };
        let mut app = App::with_state(config, store, vec![], vec![]);
        app.config_path = dir.path().join("config.toml");
        app.trigger_sync();
        assert!(app.sync_state.is_none());
        assert!(app
            .status_message
            .as_ref()
            .map(|(m, l, _)| m.contains("Refusing to sync") && *l == StatusLevel::Error)
            .unwrap_or(false));
    }

    #[test]
    fn group_membership_change_only_marks_apps_assigned_to_that_group() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice")],
            vec![content("c1", "One", "acl"), content("c2", "Two", "acl")],
            |store| {
                let g = store.create_group("A").unwrap();
                store.upsert_assignment("c1", Principal::group(&g), "viewer");
                store.clear_dirty("c1");
                store.clear_dirty("c2");
            },
        );
        app.page = Page::Groups;
        app.sidebar_focused = false;
        press(&mut app, KeyCode::Char('a'));
        press(&mut app, KeyCode::Enter);
        assert!(app.store.is_dirty("c1"));
        assert!(!app.store.is_dirty("c2"));
    }

    #[test]
    fn principal_picker_marks_existing_assignment() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice")],
            vec![content("c1", "Sales", "acl")],
            |store| {
                store.upsert_assignment("c1", Principal::user("u1"), "owner");
            },
        );
        app.page = Page::Applications;
        app.sidebar_focused = false;
        press(&mut app, KeyCode::Char('a'));
        let picker = app.picker.as_ref().unwrap();
        let user_item = picker
            .candidates
            .iter()
            .find(|item| item.kind == PickerItemKind::User)
            .unwrap();
        assert_eq!(user_item.existing_role.as_deref(), Some("owner"));
        assert!(user_item.detail.contains("assigned owner"));
    }

    #[test]
    fn sort_apps_puts_archived_content_last() {
        let dir = tempfile::tempdir().unwrap();
        let mut archived = content("c2", "Alpha", "acl");
        archived.archived = true;
        let app = app_with(
            &dir,
            vec![],
            vec![archived, content("c1", "Zulu", "acl")],
            |_| {},
        );
        assert_eq!(app.apps[0].item.guid, "c1");
        assert_eq!(app.apps[1].item.guid, "c2");
    }

    #[test]
    fn sort_apps_puts_owned_and_contributor_apps_first() {
        let dir = tempfile::tempdir().unwrap();
        let mut owned_archived = content("c1", "Alpha", "acl");
        owned_archived.archived = true;
        let owned = content("c4", "Zulu", "acl");
        let mut other = content("c2", "Beta", "acl");
        other.app_role = Some("viewer".into());
        let mut other_archived = content("c3", "Gamma", "acl");
        other_archived.app_role = Some("viewer".into());
        other_archived.archived = true;

        let app = app_with(
            &dir,
            vec![],
            vec![owned_archived, other, other_archived, owned],
            |_| {},
        );
        let guids: Vec<&str> = app.apps.iter().map(|a| a.item.guid.as_str()).collect();
        assert_eq!(guids, vec!["c4", "c1", "c2", "c3"]);
    }

    #[test]
    fn apps_flat_index_accounts_for_section_headers() {
        let dir = tempfile::tempdir().unwrap();
        let mine = content("c1", "Mine", "acl");
        let mut other = content("c2", "Other", "acl");
        other.app_role = Some("viewer".into());
        let mut app = app_with(&dir, vec![], vec![mine, other], |_| {});
        app.apps_cursor.selected = 0;
        assert_eq!(app.apps_flat_index(), 1);
        app.apps_cursor.selected = 1;
        assert_eq!(app.apps_flat_index(), 3);
    }

    #[test]
    fn group_picker_reopens_after_adding_a_member() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice"), user("u2", "bob")],
            vec![],
            |store| {
                store.create_group("Analysts").unwrap();
            },
        );
        app.page = Page::Groups;
        app.sidebar_focused = false;

        press(&mut app, KeyCode::Char('a'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            app.store.group_by_name("Analysts").unwrap().members.len(),
            1
        );

        // The cursor is on the new member row now; pressing a again should
        // still open the picker for another member.
        press(&mut app, KeyCode::Char('a'));
        assert!(app.picker.is_some());
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            app.store.group_by_name("Analysts").unwrap().members.len(),
            2
        );
    }

    #[test]
    fn assignment_views_sort_groups_before_direct_users() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_with(
            &dir,
            vec![user("u1", "alice")],
            vec![content("c1", "Sales", "acl")],
            |store| {
                let g = store.create_group("Zeta").unwrap();
                store.add_member(&g, "u1");
                store.upsert_assignment("c1", Principal::group(&g), "viewer");
                store.upsert_assignment("c1", Principal::user("u1"), "owner");
            },
        );
        let views = app.assignment_views("c1");
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].kind, AssignmentKind::Group);
        assert_eq!(views[0].label, "#Zeta");
        assert_eq!(views[1].kind, AssignmentKind::User);
        assert_eq!(views[1].label, "@alice (alice User)");
    }

    #[test]
    fn delete_group_removes_group_assignment_and_marks_dirty() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(
            &dir,
            vec![user("u1", "alice")],
            vec![content("c1", "Sales", "acl")],
            |store| {
                let g = store.create_group("Analysts").unwrap();
                store.add_member(&g, "u1");
                store.upsert_assignment("c1", Principal::group(&g), "viewer");
                store.clear_dirty("c1");
            },
        );
        let id = app.store.group_by_name("Analysts").unwrap().id.clone();
        let affected = app.store.delete_group(&id);
        app.clamp_cursors();
        assert_eq!(affected, vec!["c1"]);
        assert!(app.store.is_dirty("c1"));
        assert!(app.assignment_views("c1").is_empty());
    }
}
