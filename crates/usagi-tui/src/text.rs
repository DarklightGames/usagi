//! A `TextBuffer`'s text (a class's source code, `ScriptText`), shown in
//! the details pane with line numbers, scrolled up and down and sideways.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use usagi_runtime::usagi_pkg::{ObjectRef, Scope, TextBuffer};

use crate::details::{find_in, movement};
use crate::ui::{DIM, HEADING, SELECTED};

/// How many columns a tab goes to the next multiple of.
const TAB_WIDTH: usize = 4;
/// How far ← and → scroll.
const SIDEWAYS: usize = 8;

pub struct TextDetails {
    title: String,
    about: String,
    lines: Vec<String>,
    /// The first line shown.
    top: usize,
    /// The first column shown.
    left: usize,
    /// The line the last search found, highlighted.
    found: Option<usize>,
    /// How many lines were shown last, for paging.
    height: usize,
}

impl TextDetails {
    /// A `TextBuffer`'s text; why it can't be read, if it can't.
    pub fn new(scope: &Scope) -> Result<TextDetails, String> {
        let package = &scope.package;
        let title = package.reference(ObjectRef::Export(scope.export));
        let start = package
            .native_start(scope.export)
            .map_err(|e| e.to_string())?;
        let (buffer, _) = package
            .read_native::<TextBuffer>(scope.export, start)
            .map_err(|e| e.to_string())?;
        let lines = lines(&buffer.text.text());
        let about = match lines.len() {
            0 => "empty".to_string(),
            1 => "1 line".to_string(),
            n => format!("{} lines", n),
        };
        Ok(TextDetails {
            title,
            about,
            lines,
            top: 0,
            left: 0,
            found: None,
            height: 1,
        })
    }

    /// The last line that can be at the top: the last page's first.
    fn last_top(&self) -> usize {
        self.lines.len().saturating_sub(self.height)
    }

    pub fn key(&mut self, key: KeyEvent) {
        if let Some(delta) = movement(key) {
            // A page is what fits.
            let delta = match key.code {
                KeyCode::PageUp => -(self.height as isize),
                KeyCode::PageDown => self.height as isize,
                _ => delta,
            };
            self.top = self.top.saturating_add_signed(delta).min(self.last_top());
            return;
        }
        match key.code {
            KeyCode::Left | KeyCode::Char('h') => self.left = self.left.saturating_sub(SIDEWAYS),
            KeyCode::Right | KeyCode::Char('l') => {
                let widest = self
                    .lines
                    .iter()
                    .map(|l| l.chars().count())
                    .max()
                    .unwrap_or(0);
                self.left = (self.left + SIDEWAYS).min(widest.saturating_sub(1));
            }
            _ => {}
        }
    }

    /// Finds the next line with `query` (see [`find_in`]), scrolling it
    /// into view and highlighting it.
    pub fn find(&mut self, query: &str, here: bool) -> bool {
        // From the last match, or else from the top line shown.
        let (from, here) = match self.found {
            Some(found) => (found, here),
            None => (self.top, true),
        };
        let found = find_in(self.lines.len(), Some(from), here, query, |i| {
            vec![self.lines[i].trim().to_string()]
        });
        if let Some(line) = found {
            self.found = Some(line);
            if line < self.top || line >= self.top + self.height {
                // A few lines of what's above it, where there are some.
                self.top = line.saturating_sub(self.height / 4).min(self.last_top());
            }
        }
        found.is_some()
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect) {
        let [header, body] =
            Layout::vertical([Constraint::Length(2), Constraint::Fill(1)]).areas(area);
        frame.render_widget(
            Paragraph::new(vec![
                Line::styled(self.title.clone(), HEADING),
                Line::styled(self.about.clone(), DIM),
            ]),
            header,
        );
        self.height = (body.height as usize).max(1);
        self.top = self.top.min(self.last_top());
        let gutter = self.lines.len().max(1).to_string().len();
        let shown: Vec<Line> = self
            .lines
            .iter()
            .enumerate()
            .skip(self.top)
            .take(self.height)
            .map(|(i, line)| {
                let text: String = line.chars().skip(self.left).collect();
                let line = Line::from(vec![
                    Span::styled(format!("{:>gutter$} ", i + 1), DIM),
                    Span::raw(text),
                ]);
                if self.found == Some(i) {
                    line.style(SELECTED)
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(shown), body);
    }
}

/// Text as lines to show: split at line feeds, without the carriage
/// returns before them (source is saved with CRLF), and with tabs expanded
/// to the next multiple of [`TAB_WIDTH`] columns. No line for what follows a
/// last line feed.
pub fn lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|line| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let mut out = String::with_capacity(line.len());
            let mut column = 0;
            for c in line.chars() {
                if c == '\t' {
                    let next = (column / TAB_WIDTH + 1) * TAB_WIDTH;
                    out.extend(std::iter::repeat_n(' ', next - column));
                    column = next;
                } else {
                    out.push(c);
                    column += 1;
                }
            }
            out
        })
        .collect();
    if text.is_empty() || text.ends_with('\n') {
        lines.pop();
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitting_and_tabs() {
        assert_eq!(
            lines("class A;\r\n\tvar int B;\r\nx\ty\r\n"),
            ["class A;", "    var int B;", "x   y"]
        );
        assert_eq!(lines("ab\tc\nend"), ["ab  c", "end"]);
        assert_eq!(lines("\n"), [""]);
        assert!(lines("").is_empty());
    }
}
