pub mod pages;
pub mod sidebar;
pub mod status_bar;
pub mod theme;

use crate::app::{App, PendingAction, SyncState, ACCESS_OPTIONS, ROLE_HELP};
use crate::store::role_rank;
use ratatui::{
    layout::{Alignment, Constraint, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph},
    Frame,
};

pub fn render(f: &mut Frame, app: &mut App) {
    let area = f.area();

    let main_chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(area);
    let body_chunks =
        Layout::horizontal([Constraint::Length(24), Constraint::Min(0)]).split(main_chunks[0]);

    sidebar::render(f, app, body_chunks[0]);

    let show_filter = !app.sidebar_focused && (app.filter_editing || !app.filter_query.is_empty());
    let (page_area, filter_area) = if show_filter {
        let chunks =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(body_chunks[1]);
        (chunks[0], Some(chunks[1]))
    } else {
        (body_chunks[1], None)
    };

    match app.page {
        crate::app::Page::Users => pages::users::render(f, app, page_area),
        crate::app::Page::Groups => pages::groups::render(f, app, page_area),
        crate::app::Page::Applications => pages::applications::render(f, app, page_area),
        crate::app::Page::Settings => pages::settings::render(f, app, page_area),
    }

    if let Some(area) = filter_area {
        render_filter_bar(f, app, area);
    }

    status_bar::render(f, app, main_chunks[1]);

    if let Some(state) = &app.sync_state {
        render_sync_modal(f, app, area, state);
    } else if app.confirm.is_some() {
        render_confirm(f, app, area);
    } else if app.permissions_popup.is_some() {
        render_permissions_popup(f, app, area);
    } else if app.picker.is_some() {
        render_picker(f, app, area);
    } else if app.role_picker.is_some() {
        render_role_picker(f, app, area);
    } else if app.access_picker.is_some() {
        render_access_picker(f, app, area);
    } else if app.name_input.is_some() {
        render_name_input(f, app, area);
    }
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn modal_block<'a>(app: &App, title: String) -> Block<'a> {
    Block::default()
        .title(Span::styled(title, app.palette.style_header()))
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(app.palette.style_accent())
        .style(app.palette.block_bg())
}

fn render_filter_bar(f: &mut Frame, app: &App, area: Rect) {
    let cursor = if app.filter_editing { "█" } else { "" };
    let label = format!(" / {}{}", app.filter_query, cursor);
    let style = if app.filter_editing {
        app.palette.style_accent()
    } else {
        app.palette.style_dim()
    };
    f.render_widget(Paragraph::new(Span::styled(label, style)), area);
}

fn render_picker(f: &mut Frame, app: &App, area: Rect) {
    let Some(picker) = &app.picker else {
        return;
    };
    let filtered = app.picker_filtered_items();
    let visible = filtered.len().min(12) as u16;
    let popup = centered(area, 78, 5 + visible);
    f.render_widget(Clear, popup);

    let block = modal_block(app, picker.title.clone());
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .split(inner);

    f.render_widget(
        Paragraph::new(Span::styled(
            format!(" > {}█", picker.query),
            app.palette.style_normal(),
        )),
        chunks[0],
    );

    if filtered.is_empty() {
        f.render_widget(
            Paragraph::new(Span::styled("   No matches", app.palette.style_dim())),
            chunks[1],
        );
    } else {
        let items: Vec<ListItem> = filtered
            .iter()
            .take(12)
            .enumerate()
            .map(|(index, item)| {
                let style = if index == picker.selected {
                    app.palette.style_selected()
                } else {
                    app.palette.style_normal()
                };
                let assigned = if item.existing_role.is_some() {
                    " ✓"
                } else {
                    ""
                };
                ListItem::new(Line::from(Span::styled(
                    format!("  {:<44} {}{}", item.label, item.detail, assigned),
                    style,
                )))
            })
            .collect();
        let list = List::new(items);
        let mut state = ListState::default();
        state.select(Some(picker.selected.min(filtered.len().saturating_sub(1))));
        f.render_stateful_widget(list, chunks[1], &mut state);
    }

    f.render_widget(
        Paragraph::new(Span::styled(
            " Type:Filter  ↑/↓:Select  Enter:Choose  Esc:Cancel",
            app.palette.style_dim(),
        )),
        chunks[2],
    );
}

fn render_role_picker(f: &mut Frame, app: &App, area: Rect) {
    let Some(picker) = &app.role_picker else {
        return;
    };
    let popup = centered(area, 90, 8);
    f.render_widget(Clear, popup);

    let block = modal_block(
        app,
        format!(
            " Role for {} on {} ",
            picker.principal_label, picker.content_label
        ),
    );
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);

    let mut lines = Vec::new();
    for (index, (role, help)) in ROLE_HELP.iter().enumerate() {
        let selected = index == picker.selected;
        let current = picker.current_role.as_deref() == Some(*role);
        let marker = if selected { ">" } else { " " };
        let current_marker = if current { "●" } else { " " };
        let text = format!(" {} {} {:<9} {}", marker, current_marker, role, help);
        let style = if selected {
            app.palette.style_selected()
        } else {
            app.palette.style_normal()
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    f.render_widget(Paragraph::new(lines), chunks[0]);
    f.render_widget(
        Paragraph::new(Span::styled(
            " j/k:Select  Enter:Assign  Esc:Cancel",
            app.palette.style_dim(),
        )),
        chunks[1],
    );
}

fn render_access_picker(f: &mut Frame, app: &App, area: Rect) {
    let Some(picker) = &app.access_picker else {
        return;
    };
    let popup = centered(area, 92, 11);
    f.render_widget(Clear, popup);

    let block = modal_block(app, format!(" Access type for {} ", picker.content_label));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);

    let mut lines = Vec::new();
    for (index, (value, label, help)) in ACCESS_OPTIONS.iter().enumerate() {
        let selected = index == picker.selected;
        let current = picker.current == *value;
        let marker = if selected { ">" } else { " " };
        let current_marker = if current { "●" } else { " " };
        let style = if selected {
            app.palette.style_selected()
        } else {
            app.palette.style_normal()
        };
        lines.push(Line::from(Span::styled(
            format!(" {} {} {:<9} {}", marker, current_marker, value, label),
            style,
        )));
        let help_style = if selected {
            app.palette.style_selected()
        } else {
            app.palette.style_dim()
        };
        lines.push(Line::from(Span::styled(
            format!("              {}", help),
            help_style,
        )));
    }

    f.render_widget(Paragraph::new(lines), chunks[0]);
    f.render_widget(
        Paragraph::new(Span::styled(
            " j/k:Select  Enter:Continue  Esc:Cancel",
            app.palette.style_dim(),
        )),
        chunks[1],
    );
}

fn render_name_input(f: &mut Frame, app: &App, area: Rect) {
    let Some(input) = &app.name_input else {
        return;
    };
    let popup = centered(area, 64, 5);
    f.render_widget(Clear, popup);

    let title = match input.kind {
        crate::app::NameInputKind::NewGroup => " New Local Group ",
        crate::app::NameInputKind::RenameGroup(_) => " Rename Local Group ",
    };
    let block = modal_block(app, title.to_string());
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    f.render_widget(
        Paragraph::new(Span::styled(
            format!(" > {}█", input.buffer),
            app.palette.style_normal(),
        )),
        chunks[0],
    );
    f.render_widget(
        Paragraph::new(Span::styled(
            " Enter:Save  Esc:Cancel",
            app.palette.style_dim(),
        )),
        chunks[1],
    );
}

fn render_confirm(f: &mut Frame, app: &App, area: Rect) {
    let Some(action) = &app.confirm else {
        return;
    };
    let (title, mut lines) = confirm_content(app, action);
    let requires_public_phrase = matches!(
        action,
        PendingAction::SetAccessType { new, .. } if new == "all"
    );

    lines.push(Line::from(""));
    if requires_public_phrase {
        lines.push(Line::from(Span::styled(
            format!("  Type \"public\" to confirm: {}█", app.confirm_typed),
            app.palette.style_error(),
        )));
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "  Enter: Confirm (phrase must match)    Esc: Cancel",
            app.palette.style_dim(),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "  Enter/y: Confirm    Esc/n: Cancel",
            app.palette.style_dim(),
        )));
    }

    let height = (lines.len() as u16 + 2).min(area.height);
    let popup = centered(area, 88, height);
    f.render_widget(Clear, popup);
    let block = modal_block(app, title);
    f.render_widget(Paragraph::new(lines).block(block), popup);
}

fn confirm_content(app: &App, action: &PendingAction) -> (String, Vec<Line<'static>>) {
    match action {
        PendingAction::RemoveGroupMember {
            group_name,
            user_label,
            affected_apps,
            ..
        } => (
            " Remove Group Membership ".to_string(),
            vec![
                Line::from(Span::styled(
                    format!("  Remove {} from #{}?", user_label, group_name),
                    app.palette.style_normal(),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    format!(
                        "  This user is in a group assigned to {} application(s).",
                        affected_apps
                    ),
                    app.palette.style_warning(),
                )),
                Line::from(Span::styled(
                    "  Their managed permissions may be revoked on the next sync.",
                    app.palette.style_warning(),
                )),
            ],
        ),
        PendingAction::DeleteGroup {
            group_name,
            member_count,
            assignment_count,
            ..
        } => (
            " Delete Local Group ".to_string(),
            vec![
                Line::from(Span::styled(
                    format!("  Delete #{}?", group_name),
                    app.palette.style_normal(),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    format!(
                        "  It has {} member(s) and {} application assignment(s).",
                        member_count, assignment_count
                    ),
                    app.palette.style_normal(),
                )),
                Line::from(Span::styled(
                    "  Deleting it removes those assignments; the next sync may revoke access.",
                    app.palette.style_warning(),
                )),
            ],
        ),
        PendingAction::RemoveAssignment {
            content_label,
            principal_label,
            role,
            affected_users,
            ..
        } => (
            " Remove Access Assignment ".to_string(),
            vec![
                Line::from(Span::styled(
                    format!(
                        "  Remove {} ({}) from {}?",
                        principal_label, role, content_label
                    ),
                    app.palette.style_normal(),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    format!(
                        "  On the next sync, up to {} user(s) may lose access unless granted another way.",
                        affected_users
                    ),
                    app.palette.style_warning(),
                )),
            ],
        ),
        PendingAction::SetAccessType {
            content_label,
            old,
            new,
            ..
        } => {
            let (warning, style) = match new.as_str() {
                "acl" => (
                    "  Only the owner, collaborators, and listed users/groups will be able to view.",
                    app.palette.style_normal(),
                ),
                "logged_in" => (
                    "  Every signed-in Connect user will be able to view this content.",
                    app.palette.style_warning(),
                ),
                "all" => (
                    "  Anyone, including anonymous visitors, will be able to view this content.",
                    app.palette.style_error(),
                ),
                _ => ("", app.palette.style_normal()),
            };
            (
                " Change Access Type ".to_string(),
                vec![
                    Line::from(Span::styled(
                        format!("  Change {} from {} to {}?", content_label, old, new),
                        app.palette.style_normal(),
                    )),
                    Line::from(""),
                    Line::from(Span::styled(warning, style)),
                    Line::from(Span::styled(
                        "  This is applied to Connect immediately.",
                        app.palette.style_dim(),
                    )),
                ],
            )
        }
    }
}

fn render_permissions_popup(f: &mut Frame, app: &App, area: Rect) {
    let Some(popup) = &app.permissions_popup else {
        return;
    };
    let popup_area = centered(area, 94, (area.height.saturating_sub(2)).min(22));
    f.render_widget(Clear, popup_area);

    let block = modal_block(app, format!(" Live ACL → {} ", popup.content_label));
    let inner = block.inner(popup_area);
    f.render_widget(block, popup_area);

    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);

    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        format!("  Access: {}", popup.access_type),
        access_style(app, &popup.access_type),
    )));
    if popup.access_type != "acl" {
        lines.push(Line::from(Span::styled(
            "  ⚠ ACL entries are inactive while access is not \"Specific users or groups\".",
            app.palette.style_warning(),
        )));
    }
    lines.push(Line::from(""));

    if popup.loading {
        lines.push(Line::from(Span::styled(
            format!("  {} Loading permissions…", app.spinner()),
            app.palette.style_dim(),
        )));
    } else if let Some(error) = &popup.error {
        lines.push(Line::from(Span::styled(
            format!("  ✗ {}", error),
            app.palette.style_error(),
        )));
    } else if popup.permissions.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (no explicit permissions)",
            app.palette.style_dim(),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            format!(
                "  {:<9} {:<6} {:<44} {}",
                "Role", "Type", "Principal", "Source"
            ),
            app.palette.style_dim(),
        )));
        let mut permissions = popup.permissions.clone();
        permissions.sort_by(|a, b| {
            role_rank(&b.role).cmp(&role_rank(&a.role)).then_with(|| {
                permission_label(app, a)
                    .to_lowercase()
                    .cmp(&permission_label(app, b).to_lowercase())
            })
        });
        for permission in permissions.iter().take(12) {
            let label = permission_label(app, permission);
            let source = if permission
                .id
                .as_deref()
                .map(|id| popup.managed.iter().any(|m| m.permission_id == id))
                .unwrap_or(false)
            {
                "managed"
            } else {
                "external"
            };
            let role_style = if role_rank(&permission.role) >= 3 {
                app.palette.style_accent()
            } else if role_rank(&permission.role) == 2 {
                app.palette.style_border()
            } else {
                app.palette.style_normal()
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<9} {:<6} ", permission.role, permission.principal_type),
                    role_style,
                ),
                Span::styled(
                    format!("{:<44} ", truncate(&label, 44)),
                    app.palette.style_normal(),
                ),
                Span::styled(
                    source,
                    if source == "managed" {
                        app.palette.style_success()
                    } else {
                        app.palette.style_dim()
                    },
                ),
            ]));
        }
        if permissions.len() > 12 {
            lines.push(Line::from(Span::styled(
                format!("  … and {} more", permissions.len() - 12),
                app.palette.style_dim(),
            )));
        }
        let group_permissions = popup
            .permissions
            .iter()
            .filter(|p| p.principal_type == "group")
            .count();
        if group_permissions > 0 {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!(
                    "  {} native group permission(s) are external and are never modified by this tool.",
                    group_permissions
                ),
                app.palette.style_dim(),
            )));
        }
    }

    let max_lines = chunks[0].height as usize;
    if lines.len() > max_lines {
        lines.truncate(max_lines.saturating_sub(1));
        lines.push(Line::from(Span::styled("  …", app.palette.style_dim())));
    }
    f.render_widget(Paragraph::new(lines), chunks[0]);
    f.render_widget(
        Paragraph::new(Span::styled(" any key to close", app.palette.style_dim())),
        chunks[1],
    );
}

fn permission_label(app: &App, permission: &crate::api::types::Permission) -> String {
    if permission.principal_type == "group" {
        format!("#{} (native group)", permission.principal_guid)
    } else {
        app.user_label(&permission.principal_guid)
    }
}

fn access_style(app: &App, access: &str) -> Style {
    match access {
        "acl" => app.palette.style_success(),
        "logged_in" => app.palette.style_warning(),
        "all" => app.palette.style_error(),
        _ => app.palette.style_dim(),
    }
}

fn render_sync_modal(f: &mut Frame, app: &App, area: Rect, state: &SyncState) {
    match state {
        SyncState::Planning => {
            let popup = centered(area, 64, 7);
            f.render_widget(Clear, popup);
            let block = modal_block(app, " Sync Plan ".to_string());
            let inner = block.inner(popup);
            f.render_widget(block, popup);
            let lines = vec![
                Line::from(Span::styled(
                    format!("  {} Contacting Connect for permissions…", app.spinner()),
                    app.palette.style_normal(),
                )),
                Line::from(""),
                Line::from(Span::styled("  Esc: Cancel", app.palette.style_dim())),
            ];
            f.render_widget(Paragraph::new(lines), inner);
        }
        SyncState::Revalidating(_) => {
            let popup = centered(area, 72, 7);
            f.render_widget(Clear, popup);
            let block = modal_block(app, " Sync Plan ".to_string());
            let inner = block.inner(popup);
            f.render_widget(block, popup);
            let lines = vec![
                Line::from(Span::styled(
                    format!("  {} Revalidating the plan against Connect…", app.spinner()),
                    app.palette.style_normal(),
                )),
                Line::from(""),
                Line::from(Span::styled("  Esc: Cancel", app.palette.style_dim())),
            ];
            f.render_widget(Paragraph::new(lines), inner);
        }
        SyncState::Ready(plan) => {
            let popup = centered(area, 96, (area.height.saturating_sub(2)).min(24));
            f.render_widget(Clear, popup);
            let block = modal_block(app, " Sync Plan ".to_string());
            let inner = block.inner(popup);
            f.render_widget(block, popup);

            let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
            let max_content = chunks[0].height as usize;

            let totals = plan.totals();
            let mut lines: Vec<Line> = Vec::new();
            lines.push(Line::from(Span::styled(
                format!(
                    "  {} app(s) · +{} add  ~{} update  -{} remove  !{} conflict  ×{} error",
                    totals.apps,
                    totals.adds,
                    totals.updates,
                    totals.removes,
                    totals.conflicts,
                    totals.errors
                ),
                app.palette.style_header(),
            )));
            lines.push(Line::from(""));

            for app_plan in &plan.apps {
                let mut detail = String::new();
                if !app_plan.adds.is_empty() {
                    detail.push_str(&format!(" +{}", app_plan.adds.len()));
                }
                if !app_plan.updates.is_empty() {
                    detail.push_str(&format!(" ~{}", app_plan.updates.len()));
                }
                if !app_plan.removes.is_empty() {
                    detail.push_str(&format!(" -{}", app_plan.removes.len()));
                }
                if !app_plan.conflicts.is_empty() {
                    detail.push_str(&format!(" !{}", app_plan.conflicts.len()));
                }
                let access_warn = if app_plan.access_type != "acl" {
                    "  ⚠ ACL inactive"
                } else {
                    ""
                };
                lines.push(Line::from(Span::styled(
                    format!(
                        "  {:<38} {}{}",
                        truncate(&app_plan.content_label, 38),
                        detail.trim(),
                        access_warn
                    ),
                    if app_plan.has_conflicts() {
                        app.palette.style_warning()
                    } else {
                        app.palette.style_normal()
                    },
                )));
            }

            if !plan.errors.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    "  Could not inspect:",
                    app.palette.style_error(),
                )));
                for error in plan.errors.iter().take(4) {
                    lines.push(Line::from(Span::styled(
                        format!(
                            "    {}: {}",
                            truncate(&error.content_label, 32),
                            truncate(&error.message, 80)
                        ),
                        app.palette.style_error(),
                    )));
                }
                if plan.errors.len() > 4 {
                    lines.push(Line::from(Span::styled(
                        format!("    … and {} more", plan.errors.len() - 4),
                        app.palette.style_dim(),
                    )));
                }
            }

            let conflicts: Vec<&crate::sync::SyncConflict> = plan
                .apps
                .iter()
                .flat_map(|app| app.conflicts.iter())
                .collect();
            if !conflicts.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    "  Conflicts (left untouched):",
                    app.palette.style_warning(),
                )));
                for conflict in conflicts.iter().take(5) {
                    lines.push(Line::from(Span::styled(
                        format!("    {}", conflict_summary(conflict)),
                        app.palette.style_warning(),
                    )));
                }
                if conflicts.len() > 5 {
                    lines.push(Line::from(Span::styled(
                        format!("    … and {} more", conflicts.len() - 5),
                        app.palette.style_dim(),
                    )));
                }
            }

            let inactive = plan
                .apps
                .iter()
                .filter(|a| a.access_type != "acl" && a.has_changes())
                .count();
            if inactive > 0 {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    format!(
                        "  ⚠ {} app(s) are not set to \"Specific users or groups\"; their ACLs are inactive.",
                        inactive
                    ),
                    app.palette.style_warning(),
                )));
            }

            if lines.len() > max_content {
                lines.truncate(max_content.saturating_sub(1));
                lines.push(Line::from(Span::styled("  …", app.palette.style_dim())));
            }
            f.render_widget(Paragraph::new(lines), chunks[0]);

            let can_apply = plan.has_changes();
            let footer = if can_apply {
                " Enter/y: Revalidate and apply    Esc/n: Cancel"
            } else {
                " No safe changes to apply — Esc: Close"
            };
            f.render_widget(
                Paragraph::new(Span::styled(footer, app.palette.style_dim())),
                chunks[1],
            );
        }
        SyncState::Applying {
            total,
            done,
            failed,
            ..
        } => {
            let popup = centered(area, 68, 7);
            f.render_widget(Clear, popup);
            let block = modal_block(app, " Applying Sync ".to_string());
            let inner = block.inner(popup);
            f.render_widget(block, popup);
            let lines = vec![
                Line::from(Span::styled(
                    format!("  {} Applying {}/{} change(s)…", app.spinner(), done, total),
                    app.palette.style_normal(),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    if *failed > 0 {
                        format!("  {} failed so far", failed)
                    } else {
                        "  Please wait".to_string()
                    },
                    if *failed > 0 {
                        app.palette.style_error()
                    } else {
                        app.palette.style_dim()
                    },
                )),
            ];
            f.render_widget(Paragraph::new(lines), inner);
        }
    }
}

fn conflict_summary(conflict: &crate::sync::SyncConflict) -> String {
    let current = conflict.current_role.as_deref().unwrap_or("none");
    let desired = conflict.desired_role.as_deref().unwrap_or("none");
    match conflict.kind {
        crate::sync::ConflictKind::MissingUser => format!(
            "{} is not in the loaded user list (local role: {})",
            conflict.principal_label, desired
        ),
        _ => format!(
            "{} on {}: Connect has {}, local wants {}",
            conflict.principal_label, conflict.content_label, current, desired
        ),
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::types::{ContentItem, Permission, User};
    use crate::app::{
        AccessPickerState, AppEntry, Cursor, NameInputKind, NameInputState, PermissionsPopup,
        PickerItem, PickerItemKind, PickerKind, PickerState, RolePickerState,
    };
    use crate::config::Config;
    use crate::store::{LocalStore, ManagedPermission, Principal};
    use crate::sync::{plan_app, PlanInput, SyncPlan};
    use ratatui::{backend::TestBackend, Terminal};

    fn user(guid: &str, username: &str, name: &str) -> User {
        User {
            guid: guid.into(),
            username: username.into(),
            first_name: name.into(),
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
            app_role: None,
            content_category: None,
            dashboard_url: None,
        }
    }

    fn test_app() -> App {
        let mut store = LocalStore::default();
        let group = store.create_group("Analysts").unwrap();
        store.add_member(&group, "u1");
        store.upsert_assignment("c1", Principal::group(&group), "viewer");
        store.upsert_assignment("c1", Principal::user("u2"), "owner");
        let config = Config::default();
        let mut app = App::with_state(
            config,
            store,
            vec![user("u1", "alice", "Alice"), user("u2", "bob", "Bob")],
            vec![content("c1", "Sales Dashboard", "acl")],
        );
        app.sidebar_focused = false;
        app
    }

    fn render_to_text(app: &mut App) -> String {
        let backend = TestBackend::new(140, 45);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render(frame, app)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn renders_sidebar_and_users_page() {
        let mut app = test_app();
        app.page = crate::app::Page::Users;
        app.expanded_users.insert("u1".into());
        let text = render_to_text(&mut app);
        assert!(text.contains("POSIT ACCESS"), "{text}");
        assert!(text.contains("Users (2)"), "{text}");
        assert!(text.contains("@alice"), "{text}");
        assert!(text.contains("#Analysts"), "{text}");
        assert!(text.contains("Applications (1)"), "{text}");
    }

    #[test]
    fn renders_groups_page_with_members() {
        let mut app = test_app();
        app.page = crate::app::Page::Groups;
        app.expanded_groups
            .insert(app.store.group_by_name("Analysts").unwrap().id.clone());
        let text = render_to_text(&mut app);
        assert!(text.contains("Groups (local, 1)"), "{text}");
        assert!(text.contains("#Analysts"), "{text}");
        assert!(text.contains("members:1"), "{text}");
        assert!(text.contains("@alice"), "{text}");
    }

    #[test]
    fn renders_applications_page_with_assignments() {
        let mut app = test_app();
        app.page = crate::app::Page::Applications;
        app.expanded_apps.insert("c1".into());
        app.store.mark_dirty("c1");
        let text = render_to_text(&mut app);
        assert!(text.contains("Applications (1)"), "{text}");
        assert!(text.contains("Sales Dashboard"), "{text}");
        assert!(text.contains("[acl]"), "{text}");
        assert!(text.contains("[pending]"), "{text}");
        assert!(text.contains("#Analysts"), "{text}");
        assert!(text.contains("owner"), "{text}");
    }

    #[test]
    fn renders_owned_and_other_application_sections() {
        let mut app = test_app();
        app.apps[0].item.app_role = Some("owner".into());
        app.apps.push(AppEntry {
            item: content("c2", "Other App", "acl"),
        });
        app.apps[1].item.app_role = Some("viewer".into());
        app.sort_apps();
        app.page = crate::app::Page::Applications;

        let text = render_to_text(&mut app);
        let mine = text
            .find("My applications (owner/contributor) (1)")
            .unwrap();
        let owned = text.find("Sales Dashboard").unwrap();
        let other_header = text.find("Other applications (1)").unwrap();
        let other = text.find("Other App").unwrap();
        assert!(
            mine < owned && owned < other_header && other_header < other,
            "{text}"
        );
    }

    #[test]
    fn renders_settings_page() {
        let mut app = test_app();
        app.page = crate::app::Page::Settings;
        let text = render_to_text(&mut app);
        assert!(text.contains("Server URL"), "{text}");
        assert!(text.contains("API Key"), "{text}");
        assert!(text.contains("Access File Path"), "{text}");
        assert!(text.contains("Theme"), "{text}");
        assert!(text.contains("Last refresh"), "{text}");
    }

    #[test]
    fn renders_picker_and_role_picker() {
        let mut app = test_app();
        app.page = crate::app::Page::Applications;
        app.picker = Some(PickerState {
            kind: PickerKind::PrincipalForApp {
                content_guid: "c1".into(),
            },
            title: " Assign access to Sales Dashboard ".into(),
            query: String::new(),
            selected: 0,
            candidates: vec![
                PickerItem {
                    kind: PickerItemKind::Group,
                    key: "g".into(),
                    label: "#Analysts".into(),
                    detail: "Local group · 1 member(s)".into(),
                    existing_role: Some("viewer".into()),
                },
                PickerItem {
                    kind: PickerItemKind::User,
                    key: "u2".into(),
                    label: "@bob (Bob User)".into(),
                    detail: "Connect user".into(),
                    existing_role: None,
                },
            ],
        });
        let text = render_to_text(&mut app);
        assert!(text.contains("Assign access to Sales Dashboard"), "{text}");
        assert!(text.contains("#Analysts"), "{text}");
        assert!(text.contains("Enter:Choose"), "{text}");

        app.picker = None;
        app.role_picker = Some(RolePickerState {
            content_guid: "c1".into(),
            content_label: "Sales Dashboard".into(),
            principal: Principal::user("u2"),
            principal_label: "@bob (Bob User)".into(),
            selected: 2,
            current_role: Some("owner".into()),
        });
        let text = render_to_text(&mut app);
        assert!(text.contains("Role for @bob"), "{text}");
        assert!(text.contains("owner"), "{text}");
        assert!(text.contains("Enter:Assign"), "{text}");
    }

    #[test]
    fn renders_access_picker_and_name_input() {
        let mut app = test_app();
        app.page = crate::app::Page::Applications;
        app.access_picker = Some(AccessPickerState {
            content_guid: "c1".into(),
            content_label: "Sales Dashboard".into(),
            current: "acl".into(),
            selected: 0,
        });
        let text = render_to_text(&mut app);
        assert!(text.contains("Access type for Sales Dashboard"), "{text}");
        assert!(text.contains("Specific users or groups"), "{text}");
        assert!(text.contains("Enter:Continue"), "{text}");

        app.access_picker = None;
        app.page = crate::app::Page::Groups;
        app.name_input = Some(NameInputState {
            kind: NameInputKind::NewGroup,
            buffer: "Analysts".into(),
        });
        let text = render_to_text(&mut app);
        assert!(text.contains("New Local Group"), "{text}");
        assert!(text.contains("Analysts"), "{text}");
        assert!(text.contains("Enter:Save"), "{text}");
    }

    #[test]
    fn renders_confirmation_modal() {
        let mut app = test_app();
        app.page = crate::app::Page::Applications;
        app.confirm = Some(PendingAction::SetAccessType {
            content_guid: "c1".into(),
            content_label: "Sales Dashboard".into(),
            old: "acl".into(),
            new: "all".into(),
        });
        app.confirm_typed = "pub".into();
        let text = render_to_text(&mut app);
        assert!(text.contains("Change Access Type"), "{text}");
        assert!(
            text.contains("Anyone, including anonymous visitors"),
            "{text}"
        );
        assert!(text.contains("Type \"public\" to confirm: pub"), "{text}");
        assert!(
            text.contains("Enter: Confirm (phrase must match)"),
            "{text}"
        );
    }

    #[test]
    fn renders_permissions_popup() {
        let mut app = test_app();
        app.page = crate::app::Page::Applications;
        app.permissions_popup = Some(PermissionsPopup {
            content_guid: "c1".into(),
            content_label: "Sales Dashboard".into(),
            access_type: "all".into(),
            permissions: vec![
                Permission {
                    id: Some("1".into()),
                    content_guid: Some("c1".into()),
                    principal_guid: "u1".into(),
                    principal_type: "user".into(),
                    role: "owner".into(),
                },
                Permission {
                    id: Some("2".into()),
                    content_guid: Some("c1".into()),
                    principal_guid: "g1".into(),
                    principal_type: "group".into(),
                    role: "viewer".into(),
                },
            ],
            managed: vec![ManagedPermission {
                permission_id: "1".into(),
                principal_guid: "u1".into(),
                role: "owner".into(),
            }],
            loading: false,
            error: None,
        });
        let text = render_to_text(&mut app);
        assert!(text.contains("Live ACL"), "{text}");
        assert!(text.contains("managed"), "{text}");
        assert!(text.contains("external"), "{text}");
        assert!(text.contains("native group"), "{text}");
        assert!(text.contains("ACL entries are inactive"), "{text}");
    }

    #[test]
    fn renders_sync_modal_states() {
        let mut app = test_app();
        app.page = crate::app::Page::Applications;
        app.sync_state = Some(SyncState::Planning);
        let text = render_to_text(&mut app);
        assert!(text.contains("Sync Plan"), "{text}");
        assert!(text.contains("Contacting Connect"), "{text}");

        app.sync_state = Some(SyncState::Revalidating(SyncPlan::default()));
        let text = render_to_text(&mut app);
        assert!(text.contains("Revalidating the plan"), "{text}");

        let input = PlanInput {
            content_guid: "c1".into(),
            content_label: "Sales Dashboard".into(),
            access_type: "acl".into(),
            owner_guid: Some("u1".into()),
            desired: app.store.desired_permissions("c1"),
            managed: vec![],
            known_users: Some(app.user_labels.clone()),
            user_labels: app.user_labels.clone(),
        };
        let plan = SyncPlan {
            apps: vec![plan_app(&input, &[])],
            errors: vec![],
        };
        app.sync_state = Some(SyncState::Ready(plan));
        let text = render_to_text(&mut app);
        assert!(text.contains("Sync Plan"), "{text}");
        assert!(text.contains("add"), "{text}");
        assert!(text.contains("Revalidate and apply"), "{text}");

        app.sync_state = Some(SyncState::Applying {
            plan: SyncPlan::default(),
            total: 3,
            done: 1,
            failed: 0,
        });
        let text = render_to_text(&mut app);
        assert!(text.contains("Applying Sync"), "{text}");
        assert!(text.contains("Applying 1/3"), "{text}");
    }

    #[test]
    fn renders_empty_states_without_panicking() {
        let mut app = App::with_state(Config::default(), LocalStore::default(), vec![], vec![]);
        for page in [
            crate::app::Page::Users,
            crate::app::Page::Groups,
            crate::app::Page::Applications,
            crate::app::Page::Settings,
        ] {
            app.page = page;
            let text = render_to_text(&mut app);
            assert!(!text.is_empty());
        }
    }

    #[test]
    fn renders_cursor_on_child_rows() {
        let mut app = test_app();
        app.page = crate::app::Page::Applications;
        app.expanded_apps.insert("c1".into());
        app.apps_cursor = Cursor {
            selected: 0,
            sub_selected: Some(1),
        };
        let text = render_to_text(&mut app);
        assert!(text.contains("@bob"), "{text}");
        assert!(text.contains("owner"), "{text}");
    }
}
