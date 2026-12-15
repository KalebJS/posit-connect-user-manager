use crate::app::App;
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

    let visible = app.visible_group_indices();
    let filtering = !app.filter_query.is_empty();
    let mut items: Vec<ListItem> = Vec::new();

    if visible.is_empty() {
        let (message, style) = if filtering && !app.store.groups.is_empty() {
            (
                format!("  No matches for \"{}\"", app.filter_query),
                app.palette.style_dim(),
            )
        } else if app.store.groups.is_empty() {
            (
                "  No local groups yet. Press n to create one.".to_string(),
                app.palette.style_dim(),
            )
        } else {
            ("  No groups to show.".to_string(), app.palette.style_dim())
        };
        items.push(ListItem::new(Line::from(Span::styled(message, style))));
    }

    for (vis_idx, &group_idx) in visible.iter().enumerate() {
        let group = &app.store.groups[group_idx];
        let expanded = app.expanded_groups.contains(&group.id);
        let assigned = app.store.apps_with_group(&group.id).len();
        let selected_top = focused
            && app.groups_cursor.selected == vis_idx
            && app.groups_cursor.sub_selected.is_none();

        let marker = if expanded { "▾" } else { "▸" };
        let label = format!(
            "  {} #{}  members:{}  apps:{}",
            marker,
            group.name,
            group.members.len(),
            assigned
        );

        let style = if selected_top {
            app.palette.style_selected()
        } else {
            app.palette.style_normal()
        };
        items.push(ListItem::new(Line::from(Span::styled(label, style))));

        if expanded {
            let members = app.members_for_group_sorted(&group.id);
            if members.is_empty() {
                items.push(ListItem::new(Line::from(Span::styled(
                    "      (no members)",
                    app.palette.style_dim(),
                ))));
            } else {
                for (sub_idx, member) in members.iter().enumerate() {
                    let selected_sub = focused
                        && app.groups_cursor.selected == vis_idx
                        && app.groups_cursor.sub_selected == Some(sub_idx);
                    let known = app.user_labels.contains_key(member);
                    let label = if known {
                        app.user_label(member)
                    } else {
                        format!("[unknown user {}]", member)
                    };
                    let style = if selected_sub {
                        app.palette.style_selected()
                    } else if known {
                        app.palette.style_normal()
                    } else {
                        app.palette.style_error()
                    };
                    items.push(ListItem::new(Line::from(Span::styled(
                        format!("      {}", label),
                        style,
                    ))));
                }
            }
        }
    }

    let title = if filtering {
        format!(
            " Groups (local, {}/{}) ",
            visible.len(),
            app.store.groups.len()
        )
    } else {
        format!(" Groups (local, {}) ", app.store.groups.len())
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
        state.select(Some(app.groups_flat_index()));
    }
    f.render_stateful_widget(list, area, &mut state);
}
