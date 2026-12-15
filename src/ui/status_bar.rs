use crate::app::{App, Page, StatusLevel, SyncState};
use ratatui::{
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let line = if let Some((msg, level, _)) = &app.status_message {
        let style = match level {
            StatusLevel::Info => app.palette.style_normal(),
            StatusLevel::Success => app.palette.style_success(),
            StatusLevel::Error => app.palette.style_error(),
        };
        Line::from(Span::styled(format!("  {}", msg), style))
    } else {
        let mut spans = Vec::new();
        let busy = app.pending_fetches > 0
            || matches!(app.sync_state, Some(SyncState::Planning))
            || matches!(app.sync_state, Some(SyncState::Revalidating(_)))
            || matches!(app.sync_state, Some(SyncState::Applying { .. }));
        if busy {
            spans.push(Span::styled(
                format!("{} ", app.spinner()),
                app.palette.style_accent(),
            ));
        } else {
            spans.push(Span::raw("  "));
        }

        if app.store.dirty_count() > 0 {
            spans.push(Span::styled(
                format!("[{} pending] ", app.store.dirty_count()),
                app.palette.style_warning(),
            ));
        }

        let hints = if app.sidebar_focused {
            "Tab:Content  j/k:Nav  g/G:Top/Bot  q:Quit"
        } else if app.filter_editing {
            "Type:Filter  Enter/Esc:Done  Backspace:Delete"
        } else {
            match app.page {
                Page::Users => {
                    "j/k:Nav  Enter:Expand  a:AddGroup  d:RemoveGroup  f/:Filter  Ctrl+U:Sync  q:Quit"
                }
                Page::Groups => {
                    "j/k:Nav  Enter:Expand  n:New  r:Rename  a:AddMember  d:Delete  f/:Filter  Ctrl+U:Sync"
                }
                Page::Applications => {
                    "j/k:Nav  Enter:Expand/Role  a:Assign  r:Role  d:Remove  t:Access  p:LiveACL  Ctrl+U:Sync"
                }
                Page::Settings => "j/k:Nav  Enter/e:Edit  g/G:Top/Bot  h:Back  q:Quit",
            }
        };
        spans.push(Span::styled(hints, app.palette.style_dim()));
        Line::from(spans)
    };

    let widget = Paragraph::new(line).style(Style::default());
    f.render_widget(widget, area);
}
