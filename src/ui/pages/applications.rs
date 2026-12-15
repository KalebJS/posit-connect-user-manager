use crate::api::types::ContentItem;
use crate::app::{App, AssignmentKind, LoadState};
use crate::store::role_rank;
use ratatui::{
    layout::{Alignment, Rect},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, List, ListItem, ListState},
    Frame,
};

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let focused = !app.sidebar_focused;
    let border_style = if focused {
        app.palette.style_accent()
    } else {
        app.palette.style_border()
    };

    let visible = app.visible_app_indices();
    let filtering = !app.filter_query.is_empty();
    let mut items: Vec<ListItem> = Vec::new();

    if visible.is_empty() {
        let (message, style) = if filtering && !app.apps.is_empty() {
            (
                format!("  No matches for \"{}\"", app.filter_query),
                app.palette.style_dim(),
            )
        } else {
            match &app.apps_load {
                LoadState::Loading => (
                    format!("  {} Loading applications…", app.spinner()),
                    app.palette.style_dim(),
                ),
                LoadState::Error(e) => (format!("  ✗ {}", e), app.palette.style_error()),
                LoadState::Idle => (
                    "  No applications loaded. Configure Settings and press Ctrl+P.".to_string(),
                    app.palette.style_dim(),
                ),
                LoadState::Loaded => (
                    "  No applications found.".to_string(),
                    app.palette.style_dim(),
                ),
            }
        };
        items.push(ListItem::new(Line::from(Span::styled(message, style))));
    }

    let (mine, other): (Vec<usize>, Vec<usize>) = visible
        .iter()
        .copied()
        .partition(|&idx| app.apps[idx].item.is_owner_or_contributor());

    let mut vis_idx = 0;
    if !mine.is_empty() {
        items.push(section_row(
            app,
            format!(
                "  ── My applications (owner/contributor) ({}) ──",
                mine.len()
            ),
        ));
        for &app_idx in &mine {
            push_app_items(&mut items, app, app_idx, vis_idx, focused);
            vis_idx += 1;
        }
    }
    if !other.is_empty() {
        if !mine.is_empty() {
            items.push(section_row(
                app,
                format!("  ── Other applications ({}) ──", other.len()),
            ));
        }
        for &app_idx in &other {
            push_app_items(&mut items, app, app_idx, vis_idx, focused);
            vis_idx += 1;
        }
    }

    let title = if filtering {
        format!(" Applications ({}/{}) ", visible.len(), app.apps.len())
    } else {
        format!(" Applications ({}) ", app.apps.len())
    };

    let block = Block::default()
        .title(Span::styled(title, app.palette.style_header()))
        .title_alignment(Alignment::Left)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style)
        .style(app.palette.block_bg());

    let list = List::new(items).block(block);
    let mut state = ListState::default();
    if !visible.is_empty() {
        state.select(Some(app.apps_flat_index()));
    }
    f.render_stateful_widget(list, area, &mut state);
}

fn section_row(app: &App, label: String) -> ListItem<'static> {
    ListItem::new(Line::from(Span::styled(label, app.palette.style_header())))
}

fn push_app_items(
    items: &mut Vec<ListItem>,
    app: &App,
    app_idx: usize,
    vis_idx: usize,
    focused: bool,
) {
    let entry = &app.apps[app_idx];
    let item = &entry.item;
    let expanded = app.expanded_apps.contains(&item.guid);
    let dirty = app.store.is_dirty(&item.guid);
    let views = app.assignment_views(&item.guid);
    let group_count = views
        .iter()
        .filter(|v| v.kind == AssignmentKind::Group)
        .count();
    let user_count = views
        .iter()
        .filter(|v| v.kind == AssignmentKind::User)
        .count();
    let selected_top =
        focused && app.apps_cursor.selected == vis_idx && app.apps_cursor.sub_selected.is_none();

    items.push(ListItem::new(top_line(
        app,
        item,
        selected_top,
        expanded,
        dirty,
        group_count,
        user_count,
    )));

    if expanded {
        if views.is_empty() {
            items.push(ListItem::new(Line::from(Span::styled(
                "      (no local assignments)",
                app.palette.style_dim(),
            ))));
        } else {
            for (sub_idx, view) in views.iter().enumerate() {
                let selected_sub = focused
                    && app.apps_cursor.selected == vis_idx
                    && app.apps_cursor.sub_selected == Some(sub_idx);
                let detail = if view.kind == AssignmentKind::Group {
                    format!("  ({})", view.detail)
                } else {
                    String::new()
                };
                let text = format!(
                    "      {:<9} {:<6} {}{}",
                    view.assignment.role,
                    view.kind.label(),
                    view.label,
                    detail
                );
                let style = if selected_sub {
                    app.palette.style_selected()
                } else {
                    match role_rank(&view.assignment.role) {
                        3 => app.palette.style_accent(),
                        2 => app.palette.style_border(),
                        _ => app.palette.style_normal(),
                    }
                };
                items.push(ListItem::new(Line::from(Span::styled(text, style))));
            }
        }
    }
}

fn top_line(
    app: &App,
    item: &ContentItem,
    selected: bool,
    expanded: bool,
    dirty: bool,
    groups: usize,
    users: usize,
) -> Line<'static> {
    let marker = if expanded { "▾" } else { "▸" };
    let base_style = if selected {
        app.palette.style_selected()
    } else {
        app.palette.style_normal()
    };
    let access_style = if selected {
        base_style
    } else {
        match item.access_type() {
            "acl" => app.palette.style_success(),
            "logged_in" => app.palette.style_warning(),
            "all" => app.palette.style_error(),
            _ => app.palette.style_dim(),
        }
    };
    let pending_style = if selected {
        base_style
    } else {
        app.palette.style_warning()
    };
    let archived_style = if selected {
        base_style
    } else {
        app.palette.style_dim()
    };

    let mut spans = vec![
        Span::styled(
            format!("  {} {}  ", marker, item.display_title()),
            base_style,
        ),
        Span::styled(format!("[{}]", item.access_type()), access_style),
        Span::styled(format!("  groups:{} users:{}", groups, users), base_style),
    ];
    if dirty {
        spans.push(Span::styled(" [pending]", pending_style));
    }
    if item.archived {
        spans.push(Span::styled(" [archived]", archived_style));
    }
    Line::from(spans)
}
