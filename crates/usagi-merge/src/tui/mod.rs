//! The terminal UI: the conflicted packages, downloading their versions,
//! and the merge view.

pub mod style;
pub mod view;

use std::collections::HashSet;
use std::sync::mpsc;
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::DefaultTerminal;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};

use crate::git::{Conflict, Repo, Stage};
use style::{BAD, CURSOR_BG, KEY, OK, OURS, THEIRS, WARN, bold, dim, fg};
pub use view::{Outcome, View};

/// The next key pressed.
pub fn next_key() -> std::io::Result<KeyEvent> {
    loop {
        if let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            return Ok(key);
        }
    }
}

fn quit_key(key: &KeyEvent) -> bool {
    key.code == KeyCode::Char('q')
        || key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c')
}

/// A size in bytes, for people.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Works out `make` on another thread, showing `what` until it's done.
/// `None` if it's interrupted (q or Ctrl-C).
pub fn wait<T: Send + 'static>(
    terminal: &mut DefaultTerminal,
    what: &str,
    make: impl FnOnce() -> T + Send + 'static,
) -> std::io::Result<Option<T>> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(make());
    });
    let spinner = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
    let mut tick = 0;
    loop {
        match receive.recv_timeout(Duration::from_millis(80)) {
            Ok(value) => return Ok(Some(value)),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(std::io::Error::other("the work stopped"));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        tick += 1;
        terminal.draw(|frame| {
            let line = Line::from(vec![
                Span::styled(format!(" {} ", spinner[tick % spinner.len()]), bold(KEY)),
                Span::raw(what.to_string()),
            ]);
            frame.render_widget(Paragraph::new(vec![Line::from(""), line]), frame.area());
        })?;
        while event::poll(Duration::ZERO)? {
            if let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
                && quit_key(&key)
            {
                return Ok(None);
            }
        }
    }
}

/// Runs the merge view until it's done, saving the choices with `save`
/// whenever they change, and writing with `write` (which says what it did,
/// or why it couldn't).
pub fn resolve(
    terminal: &mut DefaultTerminal,
    view: &mut View,
    mut save: impl FnMut(&View),
    mut write: impl FnMut(&View) -> Result<String, String>,
) -> std::io::Result<Option<String>> {
    loop {
        terminal.draw(|frame| view.draw(frame))?;
        let key = next_key()?;
        let outcome = view.key(key);
        if view.dirty {
            save(view);
            view.dirty = false;
        }
        match outcome {
            None => {}
            Some(Outcome::Quit) => return Ok(None),
            Some(Outcome::Write) => {
                let result = wait_draw(terminal, view, "Writing the merged package…", &mut write)?;
                match result {
                    Ok(message) => return Ok(Some(message)),
                    Err(why) => view.say(why, true),
                }
            }
        }
    }
}

/// `write`, after showing `what` over the view.
fn wait_draw(
    terminal: &mut DefaultTerminal,
    view: &mut View,
    what: &str,
    write: &mut impl FnMut(&View) -> Result<String, String>,
) -> std::io::Result<Result<String, String>> {
    view.say(what.to_string(), false);
    terminal.draw(|frame| view.draw(frame))?;
    Ok(write(view))
}

/// What's chosen on the conflict list.
pub enum Picked {
    /// The conflict, and its versions' bytes (base, ours, theirs; the base
    /// `None` for a two-way merge).
    Merge(Box<Conflict>, [Option<Vec<u8>>; 3]),
    /// The list changed (a package was marked resolved).
    Refresh,
    Quit,
}

/// The conflicted packages: pick one, download its versions if need be.
/// `written` are those written already.
pub fn pick(
    terminal: &mut DefaultTerminal,
    repo: &Repo,
    conflicts: &[Conflict],
    written: &HashSet<String>,
    message: &mut Option<(String, bool)>,
) -> std::io::Result<Picked> {
    let mut row = 0;
    loop {
        terminal.draw(|frame| {
            let [header, list, status, keys] = Layout::vertical([
                Constraint::Length(2),
                Constraint::Min(3),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(frame.area());
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(Span::styled(
                        " Conflicted packages",
                        bold(ratatui::style::Color::White),
                    )),
                    Line::from(Span::styled(
                        format!(" {} in {}", conflicts.len(), repo.top.display()),
                        dim(),
                    )),
                ]),
                header,
            );
            let block = Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(fg(KEY));
            let inner = block.inner(list);
            frame.render_widget(block, list);
            let mut lines = Vec::new();
            if conflicts.is_empty() {
                lines.push(Line::from(Span::styled(
                    " No package is conflicted.",
                    fg(OK),
                )));
            }
            // Columns: the longest path, then a cell for each version wide
            // enough for any size ("999.9 MB").
            let path_width = conflicts
                .iter()
                .map(|c| c.path.chars().count())
                .max()
                .unwrap_or(0)
                .min(60);
            for (i, conflict) in conflicts.iter().enumerate() {
                let mut spans = vec![Span::raw(format!(" {:<path_width$}  ", conflict.path))];
                for (name, stage, color) in [
                    ("base", &conflict.stages[0], ratatui::style::Color::Gray),
                    ("ours", &conflict.stages[1], OURS),
                    ("theirs", &conflict.stages[2], THEIRS),
                ] {
                    let (value, style) = match stage {
                        None => ("none".to_string(), dim()),
                        Some(s) if s.local => ("✓".to_string(), fg(color)),
                        Some(s) => (size(s.size), fg(WARN)),
                    };
                    spans.push(Span::styled(format!("{name} {value:<8}  "), style));
                }
                if written.contains(&conflict.path) {
                    spans.push(Span::styled("written: git add it", bold(OK)));
                }
                let mut line = Line::from(spans);
                if i == row {
                    line = line.style(Style::new().bg(CURSOR_BG));
                }
                lines.push(line);
            }
            frame.render_widget(Paragraph::new(lines), inner);
            let status_line = match message {
                Some((text, bad)) => Line::from(Span::styled(
                    format!(" {text}"),
                    if *bad { bold(BAD) } else { fg(OK) },
                )),
                None => Line::from(Span::styled(
                    " ✓ downloaded · a size in yellow: still to download",
                    dim(),
                )),
            };
            frame.render_widget(Paragraph::new(status_line), status);
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(" Enter", style::key()),
                    Span::styled(" merge  ", dim()),
                    Span::styled("g", style::key()),
                    Span::styled(" git add a written one  ", dim()),
                    Span::styled("q", style::key()),
                    Span::styled(" quit", dim()),
                ])),
                keys,
            );
        })?;
        let key = next_key()?;
        *message = None;
        match key.code {
            _ if quit_key(&key) => return Ok(Picked::Quit),
            KeyCode::Esc => return Ok(Picked::Quit),
            KeyCode::Up | KeyCode::Char('k') => row = row.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                row = (row + 1).min(conflicts.len().saturating_sub(1))
            }
            KeyCode::Char('g') => {
                if let Some(conflict) = conflicts.get(row) {
                    if !written.contains(&conflict.path) {
                        *message = Some(("Write it first".into(), true));
                        continue;
                    }
                    *message = Some(match repo.add(&conflict.path) {
                        Ok(()) => (format!("{} is marked resolved", conflict.path), false),
                        Err(e) => (e, true),
                    });
                    return Ok(Picked::Refresh);
                }
            }
            KeyCode::Enter => {
                let Some(conflict) = conflicts.get(row) else {
                    continue;
                };
                if conflict.stages[1].is_none() || conflict.stages[2].is_none() {
                    *message = Some((
                        "One side deleted it: keep the other with git checkout --ours or --theirs"
                            .into(),
                        true,
                    ));
                    continue;
                }
                if let Some(bytes) = download(terminal, repo, conflict)? {
                    return Ok(Picked::Merge(Box::new(conflict.clone()), bytes));
                }
            }
            _ => {}
        }
    }
}

/// The versions of `conflict`: from the cache, or downloaded once asked.
/// `None` to go back.
fn download(
    terminal: &mut DefaultTerminal,
    repo: &Repo,
    conflict: &Conflict,
) -> std::io::Result<Option<[Option<Vec<u8>>; 3]>> {
    let missing = |stages: &[Option<Stage>; 3]| {
        stages
            .iter()
            .flatten()
            .filter(|s| !s.local)
            .map(|s| s.size)
            .sum::<u64>()
    };
    let read_all = |terminal: &mut DefaultTerminal,
                    with_base: bool,
                    download: bool|
     -> std::io::Result<Result<[Option<Vec<u8>>; 3], String>> {
        let repo = repo.clone();
        let conflict = conflict.clone();
        let what = if download {
            format!(
                "Downloading through Git LFS ({})…",
                size(missing(&conflict.stages))
            )
        } else {
            "Reading the versions…".to_string()
        };
        let result = wait(terminal, &what, move || {
            let mut bytes: [Option<Vec<u8>>; 3] = [None, None, None];
            for (i, stage) in conflict.stages.iter().enumerate() {
                if i == 0 && !with_base {
                    continue;
                }
                if let Some(stage) = stage {
                    bytes[i] = Some(repo.read(&conflict.path, stage, download)?);
                }
            }
            Ok::<_, String>(bytes)
        })?;
        Ok(result.unwrap_or_else(|| Err("Stopped".into())))
    };
    // Everything here: no need to ask.
    if missing(&conflict.stages) == 0 {
        return match read_all(terminal, true, false)? {
            Ok(bytes) => Ok(Some(bytes)),
            Err(_) => Ok(None),
        };
    }
    let mut error: Option<String> = None;
    loop {
        terminal.draw(|frame| {
            let area = frame.area();
            let mut lines = vec![
                Line::from(Span::styled(format!(" {}", conflict.path), bold(ratatui::style::Color::White))),
                Line::from(Span::styled(
                    " Some versions aren't on this machine yet. Nothing is downloaded until you ask.",
                    dim(),
                )),
                Line::from(""),
                Line::from(Span::styled(format!(" {:<8}{:<22}{}", "Version", "On this machine", "Size"), dim())),
            ];
            for (name, stage, color) in [
                ("base", &conflict.stages[0], ratatui::style::Color::Gray),
                ("ours", &conflict.stages[1], OURS),
                ("theirs", &conflict.stages[2], THEIRS),
            ] {
                let (here, size_text, style) = match stage {
                    None => ("no base (added on both sides)".to_string(), String::new(), dim()),
                    Some(s) if s.local => ("yes".to_string(), size(s.size), fg(OK)),
                    Some(s) => ("no".to_string(), size(s.size), bold(WARN)),
                };
                lines.push(Line::from(vec![
                    Span::styled(format!(" {name:<8}"), bold(color)),
                    Span::styled(format!("{here:<22}"), style),
                    Span::styled(size_text, dim()),
                ]));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(vec![
                Span::styled(" d", style::key()),
                Span::styled(format!(" download what's missing ({})", size(missing(&conflict.stages))), dim()),
            ]));
            let base_missing = conflict.stages[0].as_ref().is_some_and(|s| !s.local);
            let sides_here = conflict.stages[1..].iter().flatten().all(|s| s.local);
            if base_missing {
                lines.push(Line::from(vec![
                    Span::styled(" b", style::key()),
                    Span::styled(
                        if sides_here {
                            " without the base: a two-way merge, where every difference is a choice"
                        } else {
                            " without the base: download only ours and theirs, for a two-way merge"
                        },
                        dim(),
                    ),
                ]));
            }
            lines.push(Line::from(vec![Span::styled(" Esc", style::key()), Span::styled(" back", dim())]));
            if let Some(error) = &error {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(format!(" {error}"), bold(BAD))));
            }
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
        })?;
        let key = next_key()?;
        match key.code {
            KeyCode::Esc => return Ok(None),
            _ if quit_key(&key) => return Ok(None),
            KeyCode::Char('d') => match read_all(terminal, true, true)? {
                Ok(bytes) => return Ok(Some(bytes)),
                Err(e) => error = Some(e),
            },
            KeyCode::Char('b') => {
                let sides_here = conflict.stages[1..].iter().flatten().all(|s| s.local);
                match read_all(terminal, false, !sides_here)? {
                    Ok(bytes) => return Ok(Some(bytes)),
                    Err(e) => error = Some(e),
                }
            }
            _ => {}
        }
    }
}
