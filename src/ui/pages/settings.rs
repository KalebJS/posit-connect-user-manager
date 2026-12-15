use crate::app::App;
use ratatui::{
    layout::{Alignment, Constraint, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame,
};

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let focused = !app.sidebar_focused;
    let border_style = if focused {
        app.palette.style_accent()
    } else {
        app.palette.style_border()
    };

    let outer_block = Block::default()
        .title(Span::styled(" Settings ", app.palette.style_header()))
        .title_alignment(Alignment::Left)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style)
        .style(app.palette.block_bg());

    let inner = outer_block.inner(area);
    f.render_widget(outer_block, area);

    let chunks = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Min(0),
    ])
    .split(inner);

    let fields: [(&str, bool); 4] = [
        ("Server URL", false),
        ("API Key", true),
        ("Access File Path", false),
        ("Theme", false),
    ];

    for (i, (label, masked)) in fields.iter().enumerate() {
        let is_selected = i == app.settings_selected && focused;
        let is_editing = app.settings_editing && is_selected && i != 3;
        let value = app.settings_field_value(i);

        let display = if is_editing {
            format!("{}█", app.settings_edit_buffer)
        } else if i == 3 {
            format!("{} (Enter to cycle)", value)
        } else if *masked && !value.is_empty() {
            "●".repeat(value.len().min(32))
        } else if value.is_empty() {
            "(not set)".to_string()
        } else {
            value
        };

        let (label_style, value_style, field_border) = if is_selected {
            (
                app.palette.style_accent(),
                if is_editing {
                    app.palette.style_selected()
                } else {
                    app.palette.style_normal()
                },
                app.palette.style_accent(),
            )
        } else {
            (
                app.palette.style_dim(),
                app.palette.style_normal(),
                app.palette.style_border(),
            )
        };

        let block = Block::default()
            .title(Span::styled(format!(" {} ", label), label_style))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(field_border)
            .style(Style::default());

        let para = Paragraph::new(Line::from(Span::styled(
            format!(" {}", display),
            value_style,
        )))
        .block(block);

        f.render_widget(para, chunks[i]);
    }

    let mut lines: Vec<Line> = Vec::new();
    if let Some((stored, configured)) = &app.server_mismatch {
        lines.push(Line::from(Span::styled(
            format!(
                " ⚠ Access file belongs to {} but the configured server is {}.",
                stored, configured
            ),
            app.palette.style_error(),
        )));
        lines.push(Line::from(Span::styled(
            "   Change the access file path to a file for this server before syncing.",
            app.palette.style_error(),
        )));
        lines.push(Line::from(""));
    }

    if !app.config.is_configured() {
        lines.push(Line::from(Span::styled(
            " Enter the server URL and API key, then press Ctrl+P to load users and applications.",
            app.palette.style_warning(),
        )));
        lines.push(Line::from(""));
    }

    let refresh_val = app.config.last_refresh.as_deref().unwrap_or("Never");
    lines.push(Line::from(Span::styled(
        format!(" Last refresh: {}", refresh_val),
        app.palette.style_dim(),
    )));
    lines.push(Line::from(Span::styled(
        format!(" Config: {}", app.config_path.display()),
        app.palette.style_dim(),
    )));
    lines.push(Line::from(Span::styled(
        format!(" Access file: {}", app.access_path().display()),
        app.palette.style_dim(),
    )));

    let para = Paragraph::new(lines);
    f.render_widget(para, chunks[4]);
}
