//! A list of named values whose rows fold open to more rows, as the
//! details of native data show them (a brush's polygons, a mesh's skeleton,
//! an animation's sequences): ← → fold and open, Enter follows a reference
//! or else folds, `/` finds a row.

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row as TableRow, Table, TableState};

use crate::details::{Action, find_in, movement};
use crate::ui::{DIM, SELECTED};

/// A row of a [`FoldList`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    pub depth: usize,
    pub name: String,
    pub value: String,
    /// What identifies it if it folds open; `None` if it doesn't.
    pub fold: Option<String>,
    /// Whether it's open (set by the list).
    pub open: bool,
    /// The object it refers to, by path, if it's one; Enter goes to it.
    pub target: Option<String>,
}

impl Row {
    pub fn new(depth: usize, name: impl Into<String>, value: impl Into<String>) -> Row {
        Row {
            depth,
            name: name.into(),
            value: value.into(),
            ..Row::default()
        }
    }

    /// A row that folds open, identified by `id`.
    pub fn folding(mut self, id: impl Into<String>) -> Row {
        self.fold = Some(id.into());
        self
    }

    /// A row that refers to the object at `path`, if it's one.
    pub fn refers(mut self, path: Option<String>) -> Row {
        self.target = path;
        self
    }
}

/// Works out the rows for the rows that are open (by their ids). A folding
/// row's own rows follow it only if it's open.
pub type Build = Box<dyn Fn(&HashSet<String>) -> Vec<Row>>;

pub struct FoldList {
    build: Build,
    open: HashSet<String>,
    rows: Vec<Row>,
    state: TableState,
    /// How wide the name column is.
    name_width: u16,
}

impl FoldList {
    /// A list whose rows `build` works out, with the rows `open` open.
    pub fn new(build: Build, open: impl IntoIterator<Item = String>) -> FoldList {
        let mut list = FoldList {
            build,
            open: open.into_iter().collect(),
            rows: Vec::new(),
            state: TableState::default().with_selected(Some(0)),
            name_width: 18,
        };
        list.relist();
        list
    }

    pub fn with_name_width(mut self, width: u16) -> FoldList {
        self.name_width = width;
        self
    }

    /// Works the rows out again, keeping the selected one selected.
    fn relist(&mut self) {
        let selected = self.selected().and_then(|r| r.fold.clone());
        self.rows = (self.build)(&self.open);
        for row in &mut self.rows {
            row.open = row.fold.as_ref().is_some_and(|id| self.open.contains(id));
        }
        let row = selected
            .and_then(|id| self.rows.iter().position(|r| r.fold.as_ref() == Some(&id)))
            .or(self.state.selected())
            .map(|r| r.min(self.rows.len().saturating_sub(1)));
        self.state.select(row);
    }

    fn selected(&self) -> Option<&Row> {
        self.rows.get(self.state.selected()?)
    }

    fn set_open(&mut self, open: bool) {
        let Some(id) = self.selected().and_then(|r| r.fold.clone()) else {
            return;
        };
        if open {
            self.open.insert(id);
        } else {
            self.open.remove(&id);
        }
        self.relist();
    }

    pub fn key(&mut self, key: KeyEvent) -> Action {
        if let Some(delta) = movement(key) {
            let last = self.rows.len().saturating_sub(1);
            let current = self.state.selected().unwrap_or(0);
            self.state
                .select(Some(current.saturating_add_signed(delta).min(last)));
            return Action::None;
        }
        let Some(row) = self.selected().cloned() else {
            return Action::None;
        };
        match key.code {
            KeyCode::Right | KeyCode::Char('l') if row.open => {
                self.state
                    .select(Some(self.state.selected().unwrap_or(0) + 1));
            }
            KeyCode::Right | KeyCode::Char('l') => self.set_open(true),
            KeyCode::Left | KeyCode::Char('h') if row.open => self.set_open(false),
            KeyCode::Left | KeyCode::Char('h') => {
                // The row it's in.
                let here = self.state.selected().unwrap_or(0);
                let parent = (0..here).rev().find(|&i| self.rows[i].depth < row.depth);
                if parent.is_some() {
                    self.state.select(parent);
                }
            }
            KeyCode::Enter => match row.target {
                Some(path) => return Action::Open(path),
                None => self.set_open(!row.open),
            },
            _ => {}
        }
        Action::None
    }

    pub fn find(&mut self, query: &str, here: bool) -> bool {
        let rows = &self.rows;
        let found = find_in(rows.len(), self.state.selected(), here, query, |i| {
            vec![rows[i].name.clone(), rows[i].value.clone()]
        });
        if found.is_some() {
            self.state.select(found);
        }
        found.is_some()
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect) {
        let [list, footer] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(area);
        let height = list.height as usize;
        let selected = self.state.selected().unwrap_or(0);
        let offset = crate::tree::scroll(self.state.offset(), selected, height);
        *self.state.offset_mut() = offset;
        let rows = self.rows.iter().skip(offset).take(height).map(|row| {
            let marker = match (&row.fold, row.open) {
                (None, _) => "  ",
                (Some(_), false) => "▸ ",
                (Some(_), true) => "▾ ",
            };
            TableRow::new([
                Cell::from(format!("{}{}{}", "  ".repeat(row.depth), marker, row.name)),
                Cell::from(row.value.as_str()),
            ])
        });
        let mut window =
            TableState::default().with_selected(self.state.selected().map(|s| s - offset));
        frame.render_stateful_widget(
            Table::new(
                rows,
                [Constraint::Length(self.name_width), Constraint::Fill(1)],
            )
            .row_highlight_style(SELECTED),
            list,
            &mut window,
        );
        // A reference: say what Enter goes to.
        if let Some(row) = self.selected().filter(|r| r.target.is_some()) {
            let text = format!("Enter: go to {}", row.value);
            frame.render_widget(Paragraph::new(Line::from(Span::styled(text, DIM))), footer);
        }
    }
}
