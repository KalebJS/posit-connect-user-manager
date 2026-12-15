use anyhow::Result;
use crossterm::{
    event::EventStream,
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use futures::StreamExt;
use ratatui::{backend::CrosstermBackend, Terminal};
use std::io::{self, IsTerminal};
use tokio::time::{interval, Duration};

mod api;
mod app;
mod config;
mod error;
mod store;
mod sync;
mod ui;
mod util;

use app::App;

fn help_text() -> String {
    format!(
        "\
posit-access {} — a terminal UI for Posit Connect users, local groups, and content access

Usage:
  posit-access
  posit-access --help
  posit-access --version

On first run, set the server URL and API key in Settings.
  Config: ~/.config/posit-access/config.toml
  Access: ~/.config/posit-access/access.json",
        env!("CARGO_PKG_VERSION")
    )
}

fn cli_response(args: &[String]) -> Option<String> {
    args.first().map(|arg| match arg.as_str() {
        "--help" | "-h" => help_text(),
        "--version" | "-V" => format!("posit-access {}", env!("CARGO_PKG_VERSION")),
        other => format!("unknown argument: {other}\n\n{}", help_text()),
    })
}

/// RAII guard — restores the terminal even on panic.
struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(response) = cli_response(&args) {
        println!("{response}");
        return Ok(());
    }

    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        anyhow::bail!("posit-access is a terminal UI; run it in an interactive terminal.");
    }

    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen)?;
    let _guard = TerminalGuard;

    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.hide_cursor()?;

    let mut app = App::new()?;
    let mut event_stream = EventStream::new();
    let mut tick = interval(Duration::from_millis(250));

    loop {
        terminal.draw(|f| ui::render(f, &mut app))?;

        tokio::select! {
            maybe_event = event_stream.next() => {
                if let Some(Ok(event)) = maybe_event {
                    app.handle_crossterm_event(event);
                }
            }
            maybe_msg = app.rx.recv() => {
                if let Some(msg) = maybe_msg {
                    app.handle_app_event(msg);
                }
            }
            _ = tick.tick() => {
                app.on_tick();
            }
        }

        if app.should_quit {
            break;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_args_runs_the_tui() {
        assert!(cli_response(&[]).is_none());
    }

    #[test]
    fn help_flag_prints_usage() {
        let text = cli_response(&["--help".to_string()]).unwrap();
        assert!(text.contains("Usage:"), "{text}");
        assert!(text.contains("posit-access"), "{text}");
        assert!(text.contains("Config:"), "{text}");
    }

    #[test]
    fn version_flag_prints_package_version() {
        let text = cli_response(&["--version".to_string()]).unwrap();
        assert_eq!(text, format!("posit-access {}", env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn unknown_argument_is_reported() {
        let text = cli_response(&["bogus".to_string()]).unwrap();
        assert!(text.contains("unknown argument: bogus"), "{text}");
        assert!(text.contains("Usage:"), "{text}");
    }
}
