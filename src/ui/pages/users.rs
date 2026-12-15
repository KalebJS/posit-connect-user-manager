use crate::app::{App, LoadState};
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

    let visible = app.visible_user_indices();
    let filtering = !app.filter_query.is_empty();
    let mut items: Vec<ListItem> = Vec::new();

    if visible.is_empty() {
        let (message, style) = if filtering && !app.users.is_empty() {
            (
                format!("  No matches for \"{}\"", app.filter_query),
                app.palette.style_dim(),
            )
        } else {
            match &app.users_load {
                LoadState::Loading => (
                    format!("  {} Loading users…", app.spinner()),
                    app.palette.style_dim(),
                ),
                LoadState::Error(e) => (format!("  ✗ {}", e), app.palette.style_error()),
                LoadState::Idle => (
                    "  No users loaded. Configure Settings and press Ctrl+P.".to_string(),
                    app.palette.style_dim(),
                ),
                LoadState::Loaded => ("  No users found.".to_string(), app.palette.style_dim()),
            }
        };
        items.push(ListItem::new(Line::from(Span::styled(message, style))));
    }

    for (vis_idx, &user_idx) in visible.iter().enumerate() {
        let user = &app.users[user_idx];
        let expanded = app.expanded_users.contains(&user.guid);
        let groups = app.groups_for_user_sorted(&user.guid);
        let selected_top = focused
            && app.users_cursor.selected == vis_idx
            && app.users_cursor.sub_selected.is_none();

        let marker = if expanded { "▾" } else { "▸" };
        let name = user.display_name();
        let name_part = if name == user.username || name == user.guid {
            String::new()
        } else {
            format!("  {}", name)
        };
        let locked = if user.locked { "  LOCKED" } else { "" };
        let unconfirmed = if !user.confirmed && !user.locked {
            "  unconfirmed"
        } else {
            ""
        };
        let role = if user.user_role.is_empty() {
            "unknown"
        } else {
            user.user_role.as_str()
        };
        let label = format!(
            "  {} {}{}  [{}]  groups:{}{}{}",
            marker,
            user.handle(),
            name_part,
            role,
            groups.len(),
            locked,
            unconfirmed
        );

        let style = if selected_top {
            app.palette.style_selected()
        } else if user.locked {
            app.palette.style_error()
        } else {
            app.palette.style_normal()
        };
        items.push(ListItem::new(Line::from(Span::styled(label, style))));

        if expanded {
            if groups.is_empty() {
                items.push(ListItem::new(Line::from(Span::styled(
                    "      (no local groups)",
                    app.palette.style_dim(),
                ))));
            } else {
                for (sub_idx, group) in groups.iter().enumerate() {
                    let selected_sub = focused
                        && app.users_cursor.selected == vis_idx
                        && app.users_cursor.sub_selected == Some(sub_idx);
                    let style = if selected_sub {
                        app.palette.style_selected()
                    } else {
                        app.palette.style_normal()
                    };
                    items.push(ListItem::new(Line::from(Span::styled(
                        format!("      #{}", group.name),
                        style,
                    ))));
                }
            }
        }
    }

    let title = if filtering {
        format!(" Users ({}/{}) ", visible.len(), app.users.len())
    } else {
        format!(" Users ({}) ", app.users.len())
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
        state.select(Some(app.users_flat_index()));
    }
    f.render_stateful_widget(list, area, &mut state);
}
