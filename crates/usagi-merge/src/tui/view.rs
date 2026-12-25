//! The merge view: the groups on the left, the objects of the group under
//! the cursor on the right, chosen in bulk with a selection; an object's
//! versions side by side; and what will be written.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};

use super::style::{self, BAD, CURSOR_BG, KEY, OK, OURS, THEIRS, WARN, bold, dim, fg};
use crate::choices::{Broken, Choice, History, Resolved};
use crate::model::{Auto, Change, Merge, Side};
use crate::write::{Summary, summary};
use usagi_pkg::PackageFlags;

/// Which objects the list shows, by what each side did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideFilter {
    /// What differs between ours and theirs: all but the objects both sides
    /// changed the same way, which there's nothing to choose for.
    Differs,
    Open,
    OnlyOurs,
    OnlyTheirs,
    Both,
    /// Everything, the same on both sides too.
    All,
}

impl SideFilter {
    fn next(self) -> SideFilter {
        match self {
            SideFilter::Differs => SideFilter::Open,
            SideFilter::Open => SideFilter::OnlyOurs,
            SideFilter::OnlyOurs => SideFilter::OnlyTheirs,
            SideFilter::OnlyTheirs => SideFilter::Both,
            SideFilter::Both => SideFilter::All,
            SideFilter::All => SideFilter::Differs,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    Groups,
    Objects,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    List,
    /// An object's versions, scrolled down this many lines.
    Object(usize, usize),
    /// What will be written; scrolled.
    Write(usize),
    Help,
}

/// A row of the object list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    /// A class, and how many of its objects the list shows.
    Class(usize, usize),
    Object(usize),
}

/// What the view ends with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Write the merged package.
    Write,
    /// Leave, with the choices saved.
    Quit,
}

pub struct View<'a> {
    pub merge: &'a Merge,
    pub history: History,
    /// `ours (main)`, `theirs (rederitz-geo)`: short names of the sides.
    pub names: [String; 2],
    focus: Focus,
    mode: Mode,
    /// The row of the groups pane: 0 is the package, then each group.
    group_row: usize,
    rows: Vec<Row>,
    row: usize,
    /// The first row shown.
    top: usize,
    selected: Vec<bool>,
    filter: SideFilter,
    name_filter: String,
    /// The name filter while it's typed.
    typing: Option<String>,
    broken: Vec<Broken>,
    summary: Summary,
    message: Option<(String, Style)>,
    /// The height of the object list, as last drawn.
    page: usize,
    /// Set when the choices change, to be saved.
    pub dirty: bool,
}

const HELP: &[(&str, &str)] = &[
    ("Tab ← →", "switch between the groups and the objects"),
    ("↑ ↓ PgUp PgDn Home End", "move"),
    (
        "o t",
        "take ours, theirs: for the selection, or the object or group under the cursor",
    ),
    ("O T A", "take ours, theirs, or Auto for the whole package"),
    (
        "Space",
        "select the object; on a class, every object of the class shown",
    ),
    ("a n i", "select everything shown, nothing, the opposite"),
    (
        "f",
        "show objects changed by: any side, only ours, only theirs, both, open conflicts",
    ),
    (
        "/",
        "show objects whose path matches (* and ?); Esc clears it",
    ),
    (
        "r",
        "hand the selection (or the group) back to the choice above it",
    ),
    ("u", "undo the last choice, however many objects it covered"),
    ("c", "go to the next open conflict"),
    ("b", "go to the next broken reference"),
    ("Enter", "the object's versions, side by side"),
    ("w", "write the merged package"),
    (
        "? q",
        "this help; quit (the choices are kept for next time)",
    ),
];

fn change_mark(change: Change) -> &'static str {
    match change {
        Change::Unchanged => " ",
        Change::Added => "+",
        Change::Removed => "-",
        Change::Changed => "~",
    }
}

fn choice_text(choice: Choice) -> &'static str {
    match choice {
        Choice::Auto => "Auto",
        Choice::Ours => "Ours",
        Choice::Theirs => "Theirs",
    }
}

fn choice_color(choice: Choice) -> ratatui::style::Color {
    match choice {
        Choice::Auto => OK,
        Choice::Ours => OURS,
        Choice::Theirs => THEIRS,
    }
}

/// `pattern` (with `*` and `?`) matches `text`, ignoring case.
fn glob(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (
        pattern.to_lowercase().chars().collect(),
        text.to_lowercase().chars().collect(),
    );
    // With no wildcard, a part of the text.
    if !p.iter().any(|c| *c == '*' || *c == '?') {
        return text.to_lowercase().contains(&pattern.to_lowercase());
    }
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

impl<'a> View<'a> {
    pub fn new(merge: &'a Merge, history: History, names: [String; 2]) -> View<'a> {
        let mut view = View {
            merge,
            history,
            names,
            focus: Focus::Groups,
            mode: Mode::List,
            group_row: usize::from(!merge.groups.is_empty()),
            rows: Vec::new(),
            row: 0,
            top: 0,
            selected: vec![false; merge.objects.len()],
            filter: SideFilter::Differs,
            name_filter: String::new(),
            typing: None,
            broken: Vec::new(),
            summary: Summary::default(),
            message: None,
            page: 10,
            dirty: false,
        };
        view.refresh();
        view.rebuild();
        view
    }

    /// The group under the cursor in the groups pane, if it isn't the
    /// package.
    fn group(&self) -> Option<usize> {
        self.group_row.checked_sub(1)
    }

    /// Works out again what follows from the choices.
    fn refresh(&mut self) {
        self.broken = self.history.choices.broken(self.merge);
        self.summary = summary(self.merge, &self.history.choices);
    }

    fn shown(&self, object: usize) -> bool {
        let o = &self.merge.objects[object];
        if self.group().is_some_and(|g| o.group != g) {
            return false;
        }
        let changed = |c: Change| c != Change::Unchanged;
        let same = o.auto == Auto::Same;
        let side = match self.filter {
            SideFilter::Differs => !same,
            SideFilter::All => true,
            SideFilter::OnlyOurs => changed(o.ours_change) && !changed(o.theirs_change),
            SideFilter::OnlyTheirs => changed(o.theirs_change) && !changed(o.ours_change),
            SideFilter::Both => changed(o.ours_change) && changed(o.theirs_change) && !same,
            SideFilter::Open => self.history.choices.resolved(self.merge, object) == Resolved::Open,
        };
        let filter = self.typing.as_deref().unwrap_or(&self.name_filter);
        side && (filter.is_empty() || glob(filter, &o.path) || glob(filter, &o.reference()))
    }

    /// Makes the object list's rows again, keeping the cursor on the same
    /// object if it's still shown.
    fn rebuild(&mut self) {
        let at = self.rows.get(self.row).copied();
        self.rows.clear();
        let mut class: Option<(usize, String)> = None;
        for object in 0..self.merge.objects.len() {
            if !self.shown(object) {
                continue;
            }
            let name = self.merge.objects[object].heading();
            if class.as_ref().is_none_or(|(_, c)| *c != name) {
                self.rows.push(Row::Class(object, 0));
                class = Some((self.rows.len() - 1, name));
            }
            let (header, _) = class.as_ref().expect("set above");
            if let Row::Class(_, count) = &mut self.rows[*header] {
                *count += 1;
            }
            self.rows.push(Row::Object(object));
        }
        self.row = at
            .and_then(|at| self.rows.iter().position(|r| *r == at))
            .unwrap_or(0)
            .min(self.rows.len().saturating_sub(1));
    }

    /// The objects of a class row: those shown after it, to the next class.
    fn class_objects(&self, row: usize) -> Vec<usize> {
        self.rows[row + 1..]
            .iter()
            .map_while(|r| match r {
                Row::Object(o) => Some(*o),
                Row::Class(..) => None,
            })
            .collect()
    }

    /// The objects a choice applies to: the selection, or else the row
    /// under the cursor.
    fn targets(&self) -> Vec<usize> {
        let selected: Vec<usize> = (0..self.selected.len())
            .filter(|&i| self.selected[i])
            .collect();
        if !selected.is_empty() {
            return selected;
        }
        match self.rows.get(self.row) {
            Some(Row::Object(o)) => vec![*o],
            Some(Row::Class(..)) => self.class_objects(self.row),
            None => Vec::new(),
        }
    }

    fn changed(&mut self, what: String) {
        self.dirty = true;
        self.refresh();
        self.rebuild();
        self.message = Some((what, fg(OK)));
    }

    fn set_objects(&mut self, choice: Option<Choice>) {
        let targets = self.targets();
        if targets.is_empty() {
            return;
        }
        let n = targets.len();
        let changed = self.history.change(|c| {
            for &o in &targets {
                c.objects[o] = choice;
            }
        });
        if changed {
            let what = match choice {
                Some(choice) => format!(
                    "{} {} {}",
                    plural(n, "object takes", "objects take"),
                    choice_text(choice).to_lowercase(),
                    if n > 1 { "(one step to undo)" } else { "" }
                ),
                None => format!(
                    "{} back to their group's choice",
                    plural(n, "object", "objects")
                ),
            };
            self.selected.iter_mut().for_each(|s| *s = false);
            self.changed(what);
        }
    }

    fn set_group(&mut self, choice: Option<Choice>) {
        let group = self.group();
        let changed = self.history.change(|c| match group {
            None => c.package = choice.unwrap_or(Choice::Auto),
            Some(g) => c.groups[g] = choice,
        });
        if changed {
            let name = match group {
                None => "The package".to_string(),
                Some(g) => self.merge.groups[g].to_string(),
            };
            let what = match choice {
                Some(choice) => format!("{name} takes {}", choice_text(choice).to_lowercase()),
                None => format!("{name} takes the package's choice"),
            };
            self.changed(what);
        }
    }

    fn set_package(&mut self, choice: Choice) {
        if self.history.change(|c| c.package = choice) {
            self.changed(format!(
                "The package takes {}",
                choice_text(choice).to_lowercase()
            ));
        }
    }

    fn select(&mut self, f: impl Fn(bool) -> bool) {
        for row in &self.rows {
            if let Row::Object(o) = row {
                self.selected[*o] = f(self.selected[*o]);
            }
        }
    }

    /// Moves the cursor to the next object after it that `wanted` is true
    /// of, in any group.
    fn next(&mut self, wanted: impl Fn(&Self, usize) -> bool, what: &str) {
        let current = match self.rows.get(self.row) {
            Some(Row::Object(o)) if self.focus == Focus::Objects => *o + 1,
            _ => 0,
        };
        let n = self.merge.objects.len();
        let Some(found) = (0..n).map(|i| (current + i) % n).find(|&o| wanted(self, o)) else {
            self.message = Some((format!("No {what}"), fg(OK)));
            return;
        };
        self.group_row = self.merge.objects[found].group + 1;
        self.filter = if self.merge.objects[found].auto == Auto::Same {
            SideFilter::All
        } else {
            SideFilter::Differs
        };
        self.name_filter.clear();
        self.rebuild();
        self.row = self
            .rows
            .iter()
            .position(|r| *r == Row::Object(found))
            .unwrap_or(0);
        self.focus = Focus::Objects;
    }

    fn move_by(&mut self, delta: isize) {
        match self.focus {
            Focus::Groups => {
                let last = self.merge.groups.len();
                self.group_row = self.group_row.saturating_add_signed(delta).min(last);
                self.row = 0;
                self.rebuild();
            }
            Focus::Objects => {
                let last = self.rows.len().saturating_sub(1);
                self.row = self.row.saturating_add_signed(delta).min(last);
            }
        }
    }

    /// Handles a key; `Some` when the view is done.
    pub fn key(&mut self, key: KeyEvent) -> Option<Outcome> {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return Some(Outcome::Quit);
        }
        self.message = None;
        if let Some(text) = &mut self.typing {
            match key.code {
                KeyCode::Enter => {
                    self.name_filter = self.typing.take().unwrap_or_default();
                }
                KeyCode::Esc => {
                    self.typing = None;
                }
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Char(c) => text.push(c),
                _ => {}
            }
            self.rebuild();
            return None;
        }
        match self.mode {
            Mode::Help => {
                self.mode = Mode::List;
                return None;
            }
            Mode::Object(object, scroll) => {
                match key.code {
                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => self.mode = Mode::List,
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.mode = Mode::Object(object, scroll.saturating_sub(1))
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        self.mode = Mode::Object(object, scroll + 1)
                    }
                    KeyCode::Char(c @ ('o' | 't' | 'r')) => {
                        let choice = match c {
                            'o' => Some(Choice::Ours),
                            't' => Some(Choice::Theirs),
                            _ => None,
                        };
                        self.selected.iter_mut().for_each(|s| *s = false);
                        let before = self.row;
                        if let Some(row) = self.rows.iter().position(|r| *r == Row::Object(object))
                        {
                            self.row = row;
                        }
                        self.set_objects(choice);
                        self.row = before.min(self.rows.len().saturating_sub(1));
                    }
                    KeyCode::Char('u') => self.undo(),
                    _ => {}
                }
                return None;
            }
            Mode::Write(scroll) => {
                match key.code {
                    KeyCode::Char('y') | KeyCode::Enter if self.writable() => {
                        return Some(Outcome::Write);
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.mode = Mode::Write(scroll.saturating_sub(1))
                    }
                    KeyCode::Down | KeyCode::Char('j') => self.mode = Mode::Write(scroll + 1),
                    _ => self.mode = Mode::List,
                }
                return None;
            }
            Mode::List => {}
        }
        let page = self.page.max(1) as isize;
        match key.code {
            KeyCode::Char('q') => return Some(Outcome::Quit),
            KeyCode::Char('?') => self.mode = Mode::Help,
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = match self.focus {
                    Focus::Groups => Focus::Objects,
                    Focus::Objects => Focus::Groups,
                }
            }
            KeyCode::Left | KeyCode::Char('h') => self.focus = Focus::Groups,
            KeyCode::Right | KeyCode::Char('l') => self.focus = Focus::Objects,
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1),
            KeyCode::PageUp => self.move_by(-page),
            KeyCode::PageDown => self.move_by(page),
            KeyCode::Home => self.move_by(isize::MIN / 2),
            KeyCode::End => self.move_by(isize::MAX / 2),
            KeyCode::Char('O') => self.set_package(Choice::Ours),
            KeyCode::Char('T') => self.set_package(Choice::Theirs),
            KeyCode::Char('A') => self.set_package(Choice::Auto),
            KeyCode::Char('u') => self.undo(),
            KeyCode::Char('w') => self.mode = Mode::Write(0),
            KeyCode::Char('f') => {
                self.filter = self.filter.next();
                self.rebuild();
            }
            KeyCode::Char('/') => {
                self.typing = Some(self.name_filter.clone());
                self.focus = Focus::Objects;
            }
            KeyCode::Esc => {
                if !self.name_filter.is_empty() || self.filter != SideFilter::Differs {
                    self.name_filter.clear();
                    self.filter = SideFilter::Differs;
                    self.rebuild();
                } else if self.selected.iter().any(|s| *s) {
                    self.selected.iter_mut().for_each(|s| *s = false);
                }
            }
            KeyCode::Char('c') => self.next(
                |v, o| v.history.choices.resolved(v.merge, o) == Resolved::Open,
                "open conflicts",
            ),
            KeyCode::Char('b') => {
                let referrers: Vec<usize> =
                    self.broken.iter().filter_map(|b| b.from.or(b.to)).collect();
                self.next(move |_, o| referrers.contains(&o), "broken references");
            }
            _ => match self.focus {
                Focus::Groups => self.group_key(key),
                Focus::Objects => self.object_key(key),
            },
        }
        None
    }

    fn undo(&mut self) {
        if self.history.undo() {
            self.changed("Undone".into());
        } else {
            self.message = Some(("Nothing to undo".into(), dim()));
        }
    }

    fn group_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('o') => self.set_group(Some(Choice::Ours)),
            KeyCode::Char('t') => self.set_group(Some(Choice::Theirs)),
            KeyCode::Char('a') if self.group().is_none() => self.set_package(Choice::Auto),
            KeyCode::Char('a') => self.set_group(Some(Choice::Auto)),
            KeyCode::Char('r') if self.group().is_some() => self.set_group(None),
            KeyCode::Enter => self.focus = Focus::Objects,
            _ => {}
        }
    }

    fn object_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char(' ') => {
                match self.rows.get(self.row).copied() {
                    Some(Row::Object(o)) => self.selected[o] = !self.selected[o],
                    Some(Row::Class(..)) => {
                        let objects = self.class_objects(self.row);
                        let all = objects.iter().all(|o| self.selected[*o]);
                        for o in objects {
                            self.selected[o] = !all;
                        }
                    }
                    None => {}
                }
                self.move_by(1);
            }
            KeyCode::Char('a') => self.select(|_| true),
            KeyCode::Char('n') => self.select(|_| false),
            KeyCode::Char('i') => self.select(|s| !s),
            KeyCode::Char('o') => self.set_objects(Some(Choice::Ours)),
            KeyCode::Char('t') => self.set_objects(Some(Choice::Theirs)),
            KeyCode::Char('r') => self.set_objects(None),
            KeyCode::Enter => {
                if let Some(Row::Object(o)) = self.rows.get(self.row) {
                    self.mode = Mode::Object(*o, 0);
                }
            }
            _ => {}
        }
    }

    fn writable(&self) -> bool {
        self.history.choices.open(self.merge).next().is_none() && self.broken.is_empty()
    }

    /// Shows a message on the status line.
    pub fn say(&mut self, message: String, bad: bool) {
        self.message = Some((message, if bad { bold(BAD) } else { fg(OK) }));
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let [header, body, status, keys] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(3),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);
        self.draw_header(frame, header);
        let [left, right] =
            Layout::horizontal([Constraint::Length(36), Constraint::Min(20)]).areas(body);
        self.draw_groups(frame, left);
        self.draw_objects(frame, right);
        self.draw_status(frame, status);
        frame.render_widget(Paragraph::new(self.keys_line()), keys);
        match self.mode {
            Mode::List => {}
            Mode::Help => self.draw_help(frame, body),
            Mode::Object(object, scroll) => self.draw_object(frame, body, object, scroll),
            Mode::Write(scroll) => self.draw_write(frame, body, scroll),
        }
    }

    fn draw_header(&self, frame: &mut Frame, area: Rect) {
        let open = self.history.choices.open(self.merge).count();
        let mut spans = vec![
            Span::styled(
                format!(" {} ", self.merge.name),
                bold(ratatui::style::Color::White),
            ),
            Span::styled("  ours ", dim()),
            Span::styled(self.names[0].clone(), bold(OURS)),
            Span::styled("  theirs ", dim()),
            Span::styled(self.names[1].clone(), bold(THEIRS)),
        ];
        if self.merge.two_way() {
            spans.push(Span::styled(
                "  two-way: no base, every difference is a choice",
                fg(WARN),
            ));
        }
        let state = if open > 0 {
            Span::styled(
                format!("{} open", plural(open, "conflict", "conflicts")),
                bold(BAD),
            )
        } else if !self.broken.is_empty() {
            Span::styled(
                format!(
                    "{} broken",
                    plural(self.broken.len(), "reference", "references")
                ),
                bold(BAD),
            )
        } else {
            Span::styled("ready to write (w)", bold(OK))
        };
        let mut counts = vec![
            Span::styled(" ", dim()),
            Span::styled(
                format!("{} objects differ", self.merge.objects.len()),
                dim(),
            ),
            Span::styled("  from ours ", dim()),
            Span::styled(self.summary.from_ours.to_string(), fg(OURS)),
            Span::styled("  from theirs ", dim()),
            Span::styled(self.summary.from_theirs.to_string(), fg(THEIRS)),
            Span::styled("  same on both ", dim()),
            Span::styled(self.summary.same.to_string(), fg(OK)),
        ];
        let flags = self.summary.flags;
        if flags.ours != flags.theirs {
            counts.push(Span::styled("  flags ", dim()));
            counts.push(Span::styled(
                crate::write::Flags::describe(flags.written),
                fg(if flags.written == flags.ours {
                    OURS
                } else if flags.written == flags.theirs {
                    THEIRS
                } else {
                    OK
                }),
            ));
        }
        counts.push(Span::styled("  ", dim()));
        counts.push(state);
        frame.render_widget(
            Paragraph::new(vec![Line::from(spans), Line::from(counts)]),
            area,
        );
    }

    fn pane(&self, title: Line<'static>, focused: bool) -> Block<'static> {
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(if focused { fg(KEY) } else { dim() })
            .title(title)
    }

    fn draw_groups(&self, frame: &mut Frame, area: Rect) {
        let block = self.pane(Line::from(" Groups "), self.focus == Focus::Groups);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let choices = &self.history.choices;
        let mut lines = Vec::new();
        let width = inner.width as usize;
        let package_open = choices.open(self.merge).count();
        // Wide enough for the longest name, as the pane allows.
        let name_width = self
            .merge
            .groups
            .iter()
            .map(|g| g.chars().count())
            .max()
            .unwrap_or(0)
            .max(12)
            .min(width.saturating_sub(18).max(8));
        let row = |name: String,
                   choice: Choice,
                   inherited: bool,
                   extra: usize,
                   open: usize,
                   ours: usize,
                   theirs: usize,
                   cursor: bool| {
            let mut spans = vec![Span::styled(
                format!(" {:<w$.w$} ", name, w = name_width),
                Style::new().add_modifier(Modifier::BOLD),
            )];
            let mut choice_style = fg(choice_color(choice));
            if inherited {
                choice_style = choice_style.add_modifier(Modifier::DIM);
            }
            let text = choice_text(choice).to_string();
            let extra_text = if extra > 0 {
                format!("+{extra}")
            } else {
                String::new()
            };
            spans.push(Span::styled(format!("{text:<6}"), choice_style));
            spans.push(Span::styled(format!("{extra_text:<5}"), fg(WARN)));
            if open > 0 {
                spans.push(Span::styled(format!("!{open:<4}"), bold(BAD)));
            } else {
                spans.push(Span::styled("     ", dim()));
            }
            let mut line = Line::from(spans);
            if cursor {
                line = line.style(Style::new().bg(CURSOR_BG));
            }
            let counts = if ours == 0 && theirs == 0 {
                Line::from(Span::styled("   same on both: nothing to choose", dim()))
            } else {
                Line::from(vec![
                    Span::styled("   ", dim()),
                    Span::styled(format!("{ours}"), fg(OURS)),
                    Span::styled(" ours · ", dim()),
                    Span::styled(format!("{theirs}"), fg(THEIRS)),
                    Span::styled(" theirs", dim()),
                ])
            };
            let counts = if cursor {
                counts.style(Style::new().bg(CURSOR_BG))
            } else {
                counts
            };
            let _ = width;
            (line, counts)
        };
        let changed = |c: Change| c != Change::Unchanged;
        let differs = |o: &&crate::model::Object| o.auto != Auto::Same;
        let total_ours = self
            .merge
            .objects
            .iter()
            .filter(differs)
            .filter(|o| changed(o.ours_change))
            .count();
        let total_theirs = self
            .merge
            .objects
            .iter()
            .filter(differs)
            .filter(|o| changed(o.theirs_change))
            .count();
        let (a, b) = row(
            "Package".into(),
            choices.package,
            false,
            0,
            package_open,
            total_ours,
            total_theirs,
            self.group_row == 0,
        );
        lines.push(a);
        lines.push(b);
        lines.push(Line::from(""));
        for (g, name) in self.merge.groups.iter().enumerate() {
            let objects: Vec<usize> = self.merge.in_group(g).collect();
            let overrides = objects
                .iter()
                .filter(|&&o| choices.objects[o].is_some())
                .count();
            let open = objects
                .iter()
                .filter(|&&o| choices.resolved(self.merge, o) == Resolved::Open)
                .count();
            let ours = objects
                .iter()
                .filter(|&&o| differs(&&self.merge.objects[o]))
                .filter(|&&o| changed(self.merge.objects[o].ours_change))
                .count();
            let theirs = objects
                .iter()
                .filter(|&&o| differs(&&self.merge.objects[o]))
                .filter(|&&o| changed(self.merge.objects[o].theirs_change))
                .count();
            let (a, b) = row(
                name.clone(),
                choices.group(g),
                choices.groups[g].is_none(),
                overrides,
                open,
                ours,
                theirs,
                self.group_row == g + 1,
            );
            lines.push(a);
            lines.push(b);
        }
        // Keep the cursor's group in view.
        let cursor_line = if self.group_row == 0 {
            0
        } else {
            3 + (self.group_row - 1) * 2
        };
        let height = inner.height as usize;
        let scroll = (cursor_line + 2).saturating_sub(height);
        frame.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), inner);
    }

    fn draw_objects(&mut self, frame: &mut Frame, area: Rect) {
        let group = match self.group() {
            Some(g) => self.merge.groups[g].clone(),
            None => "Every group".into(),
        };
        let filter = match self.filter {
            SideFilter::Differs => "",
            SideFilter::OnlyOurs => " · changed only by ours",
            SideFilter::OnlyTheirs => " · changed only by theirs",
            SideFilter::Both => " · changed by both, differently",
            SideFilter::Open => " · open conflicts",
            SideFilter::All => " · everything, same on both too",
        };
        // How many the default hides, so they can be found.
        let same = match self.filter {
            SideFilter::Differs => (0..self.merge.objects.len())
                .filter(|&o| {
                    let object = &self.merge.objects[o];
                    object.auto == Auto::Same && self.group().is_none_or(|g| object.group == g)
                })
                .count(),
            _ => 0,
        };
        let name = match (&self.typing, self.name_filter.is_empty()) {
            (Some(t), _) => format!(" · /{t}▏"),
            (None, false) => format!(" · /{}", self.name_filter),
            _ => String::new(),
        };
        let selected = self.selected.iter().filter(|s| **s).count();
        let mut title = vec![
            Span::styled(
                format!(" {group}"),
                Style::new().add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("{filter}{name} "), fg(WARN)),
        ];
        if same > 0 {
            title.push(Span::styled(
                format!("{same} same on both hidden (f) "),
                dim(),
            ));
        }
        if selected > 0 {
            title.push(Span::styled(format!("{selected} selected "), bold(KEY)));
        }
        let block = self.pane(Line::from(title), self.focus == Focus::Objects);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let height = inner.height as usize;
        self.page = height.saturating_sub(1);
        if self.rows.is_empty() {
            let text = if self.merge.objects.is_empty() {
                "Nothing differs."
            } else if same > 0 && self.name_filter.is_empty() && self.typing.is_none() {
                "Both sides changed everything here the same way: nothing to choose (f shows them)."
            } else {
                "No objects here match."
            };
            frame.render_widget(
                Paragraph::new(Span::styled(format!(" {text}"), dim())),
                inner,
            );
            return;
        }
        if self.row < self.top {
            self.top = self.row;
        } else if self.row >= self.top + height {
            self.top = self.row + 1 - height;
        }
        let width = inner.width as usize;
        let choices = &self.history.choices;
        let mut lines = Vec::new();
        for (i, row) in self.rows.iter().enumerate().skip(self.top).take(height) {
            let cursor = i == self.row && self.focus == Focus::Objects;
            let line = match *row {
                Row::Class(object, count) => {
                    let class = self.merge.objects[object].heading();
                    Line::from(vec![
                        Span::styled(format!(" {class}"), bold(ratatui::style::Color::White)),
                        Span::styled(format!("  {count}"), dim()),
                    ])
                }
                Row::Object(o) => {
                    let object = &self.merge.objects[o];
                    let resolved = choices.resolved(self.merge, o);
                    let (taken, color) = match resolved {
                        Resolved::Open => ("conflict".to_string(), BAD),
                        Resolved::Side(side) => {
                            let gone = object.export(side).is_none();
                            let name = match side {
                                Side::Ours => "ours",
                                Side::Theirs => "theirs",
                            };
                            let text = if object.auto == Auto::Same
                                && choices.effective(self.merge, o) == Choice::Auto
                            {
                                "same".to_string()
                            } else if gone {
                                format!("{name}: gone")
                            } else {
                                name.to_string()
                            };
                            let color = if object.auto == Auto::Same {
                                OK
                            } else {
                                style::side(side)
                            };
                            (text, color)
                        }
                    };
                    let marker = if self.selected[o] { "[x]" } else { "[ ]" };
                    let dot = if choices.objects[o].is_some() {
                        "•"
                    } else {
                        " "
                    };
                    let path_width = width.saturating_sub(4 + 2 + 3 + 13 + 5).max(8);
                    let mut path: String = object.listed().chars().take(path_width).collect();
                    let pad = path_width.saturating_sub(path.chars().count());
                    path.push_str(&" ".repeat(pad));
                    let ours_mark = change_mark(object.ours_change);
                    let theirs_mark = change_mark(object.theirs_change);
                    let broken = self
                        .broken
                        .iter()
                        .any(|b| b.from == Some(o) || b.to == Some(o));
                    Line::from(vec![
                        Span::styled(
                            format!(" {marker}"),
                            if self.selected[o] { bold(KEY) } else { dim() },
                        ),
                        Span::styled(format!("{dot} "), bold(WARN)),
                        Span::styled(ours_mark.to_string(), bold(OURS)),
                        Span::styled(format!("{theirs_mark} "), bold(THEIRS)),
                        Span::raw(path),
                        Span::styled(format!(" {:<12}", taken), bold(color)),
                        Span::styled(if broken { " !ref" } else { "" }, bold(BAD)),
                    ])
                }
            };
            let line = if cursor {
                line.style(Style::new().bg(CURSOR_BG))
            } else {
                line
            };
            lines.push(line);
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn draw_status(&self, frame: &mut Frame, area: Rect) {
        let line = match &self.message {
            Some((text, style)) => Line::from(Span::styled(format!(" {text}"), *style)),
            None => {
                let mut spans = vec![Span::styled(" columns: ", dim())];
                spans.push(Span::styled("ours", fg(OURS)));
                spans.push(Span::styled(" and ", dim()));
                spans.push(Span::styled("theirs", fg(THEIRS)));
                spans.push(Span::styled(
                    " changes (+ added, - removed, ~ changed) · ",
                    dim(),
                ));
                spans.push(Span::styled("•", bold(WARN)));
                spans.push(Span::styled(" chosen for the object · takes", dim()));
                Line::from(spans)
            }
        };
        frame.render_widget(Paragraph::new(line), area);
    }

    fn keys_line(&self) -> Line<'static> {
        let pairs: &[(&str, &str)] = match (self.mode, self.focus) {
            (Mode::Object(..), _) => &[
                ("o/t", "take ours/theirs"),
                ("r", "back to group"),
                ("u", "undo"),
                ("Esc", "back"),
            ],
            (Mode::Write(_), _) if self.writable() => &[("y", "write"), ("Esc", "back")],
            (Mode::Write(_), _) => &[("Esc", "back")],
            (Mode::Help, _) => &[("any key", "back")],
            (Mode::List, Focus::Groups) => &[
                ("o/t/a", "group takes ours/theirs/auto"),
                ("r", "reset"),
                ("O/T/A", "package"),
                ("Tab", "objects"),
                ("u", "undo"),
                ("c", "next conflict"),
                ("w", "write"),
                ("?", "help"),
            ],
            (Mode::List, Focus::Objects) => &[
                ("Space", "select"),
                ("a/n/i", "all/none/invert"),
                ("f", "filter"),
                ("/", "name"),
                ("o/t", "take"),
                ("r", "reset"),
                ("u", "undo"),
                ("Enter", "open"),
                ("w", "write"),
                ("?", "help"),
            ],
        };
        let mut spans = vec![Span::raw(" ")];
        for (key, what) in pairs {
            spans.push(Span::styled(key.to_string(), style::key()));
            spans.push(Span::styled(format!(" {what}  "), dim()));
        }
        Line::from(spans)
    }

    fn overlay(&self, frame: &mut Frame, area: Rect, title: Line<'static>) -> Rect {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(fg(KEY))
            .title(title);
        let inner = block.inner(area);
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        inner
    }

    fn draw_help(&self, frame: &mut Frame, area: Rect) {
        let inner = self.overlay(frame, area, Line::from(" Keys "));
        let lines: Vec<Line> = HELP
            .iter()
            .map(|(k, what)| {
                Line::from(vec![
                    Span::styled(format!(" {k:<24}"), style::key()),
                    Span::raw(what.to_string()),
                ])
            })
            .collect();
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    }

    fn draw_object(&self, frame: &mut Frame, area: Rect, o: usize, scroll: usize) {
        let object = &self.merge.objects[o];
        let choices = &self.history.choices;
        let title = Line::from(vec![
            Span::styled(
                format!(" {} ", object.reference()),
                bold(ratatui::style::Color::White),
            ),
            Span::styled(format!("{} ", object.class), dim()),
        ]);
        let inner = self.overlay(frame, area, title);
        let mut lines = Vec::new();
        let did = |change: Change| match change {
            Change::Unchanged => "unchanged",
            Change::Added => "added",
            Change::Removed => "removed",
            Change::Changed => "changed",
        };
        let two_way = self.merge.two_way();
        if two_way {
            lines.push(Line::from(vec![
                Span::styled(" No base: ", fg(WARN)),
                Span::raw(match (object.ours, object.theirs) {
                    (Some(_), None) => "only ours has it",
                    (None, Some(_)) => "only theirs has it",
                    _ => "it differs",
                }),
            ]));
        } else {
            lines.push(Line::from(vec![
                Span::styled(" ours ", dim()),
                Span::styled(did(object.ours_change), bold(OURS)),
                Span::styled(" it · theirs ", dim()),
                Span::styled(did(object.theirs_change), bold(THEIRS)),
                Span::styled(" it", dim()),
            ]));
        }
        let (taken, color) = match choices.resolved(self.merge, o) {
            Resolved::Open => ("open: choose o or t".to_string(), BAD),
            Resolved::Side(side) => (
                format!(
                    "takes {}{}",
                    match side {
                        Side::Ours => "ours",
                        Side::Theirs => "theirs",
                    },
                    if choices.objects[o].is_some() {
                        " (chosen for it)"
                    } else {
                        ""
                    }
                ),
                style::side(side),
            ),
        };
        lines.push(Line::from(vec![
            Span::styled(" ", dim()),
            Span::styled(taken, bold(color)),
        ]));
        for b in self
            .broken
            .iter()
            .filter(|b| b.from == Some(o) || b.to == Some(o))
        {
            lines.push(Line::from(Span::styled(
                format!(
                    " ! {} refers to {}, which is left out",
                    b.from_reference, b.to_reference
                ),
                bold(BAD),
            )));
        }
        lines.push(Line::from(""));
        // The properties either side changed: base, ours, theirs.
        let mut names: Vec<String> = Vec::new();
        for p in object
            .ours_properties
            .iter()
            .chain(&object.theirs_properties)
        {
            if !names.iter().any(|n| n.eq_ignore_ascii_case(&p.name)) {
                names.push(p.name.clone());
            }
        }
        let width = inner.width as usize;
        let columns = if two_way { 2 } else { 3 };
        let name_width = names
            .iter()
            .map(|n| n.len())
            .max()
            .unwrap_or(8)
            .clamp(8, 28);
        let value_width = (width.saturating_sub(name_width + 2) / columns).max(10) - 1;
        let cell = |text: &str| -> String {
            let mut t: String = text.chars().take(value_width).collect();
            if text.chars().count() > value_width {
                t.pop();
                t.push('…');
            }
            format!("{t:<value_width$} ")
        };
        let mut header = vec![Span::styled(
            format!(" {:<name_width$} ", "Property"),
            dim(),
        )];
        if two_way {
            header.push(Span::styled(cell("ours"), bold(OURS)));
            header.push(Span::styled(cell("theirs"), bold(THEIRS)));
        } else {
            header.push(Span::styled(cell("base"), dim()));
            header.push(Span::styled(cell("ours"), bold(OURS)));
            header.push(Span::styled(cell("theirs"), bold(THEIRS)));
        }
        lines.push(Line::from(header));
        if names.is_empty() {
            lines.push(Line::from(Span::styled(" No property changed.", dim())));
        }
        for name in &names {
            let find = |list: &[usagi_pkg::diff::PropertyDiff]| {
                list.iter()
                    .find(|p| p.name.eq_ignore_ascii_case(name))
                    .cloned()
            };
            let (ours, theirs) = (
                find(&object.ours_properties),
                find(&object.theirs_properties),
            );
            let mut spans = vec![Span::raw(format!(" {name:<name_width$.name_width$} "))];
            let none = "—";
            if two_way {
                let p = ours.expect("two-way lists ours to theirs");
                spans.push(Span::styled(
                    cell(p.old.as_deref().unwrap_or(none)),
                    fg(OURS),
                ));
                spans.push(Span::styled(
                    cell(p.new.as_deref().unwrap_or(none)),
                    fg(THEIRS),
                ));
            } else {
                let base = ours
                    .as_ref()
                    .or(theirs.as_ref())
                    .and_then(|p| p.old.clone());
                let base = base.as_deref().unwrap_or(none).to_string();
                let value = |p: &Option<usagi_pkg::diff::PropertyDiff>| match p {
                    Some(p) => (p.new.clone().unwrap_or_else(|| none.into()), true),
                    None => (base.clone(), false),
                };
                let (o_text, o_changed) = value(&ours);
                let (t_text, t_changed) = value(&theirs);
                spans.push(Span::styled(cell(&base), dim()));
                spans.push(Span::styled(
                    cell(&o_text),
                    if o_changed { bold(OURS) } else { dim() },
                ));
                spans.push(Span::styled(
                    cell(&t_text),
                    if t_changed { bold(THEIRS) } else { dim() },
                ));
            }
            lines.push(Line::from(spans));
        }
        let mut notes = Vec::new();
        if object.ours_other {
            notes.push((
                if two_way {
                    "Its data differs"
                } else {
                    "ours changed its data"
                },
                OURS,
            ));
        }
        if object.theirs_other {
            notes.push(("theirs changed its data", THEIRS));
        }
        if !notes.is_empty() {
            lines.push(Line::from(""));
            let what = match object.sequence {
                Some(_) => "its keys: the animation itself",
                None => "native data, flags or size",
            };
            for (note, color) in notes {
                lines.push(Line::from(Span::styled(
                    format!(" {note} ({what}), not shown here"),
                    fg(color),
                )));
            }
        }
        frame.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), inner);
    }

    fn draw_write(&self, frame: &mut Frame, area: Rect, scroll: usize) {
        let inner = self.overlay(frame, area, Line::from(" Write the merged package "));
        let open: Vec<usize> = self.history.choices.open(self.merge).collect();
        let s = &self.summary;
        let mut lines = vec![
            Line::from(vec![
                Span::styled(" From ours:   ", dim()),
                Span::styled(plural(s.from_ours, "object", "objects"), bold(OURS)),
            ]),
            Line::from(vec![
                Span::styled(" From theirs: ", dim()),
                Span::styled(plural(s.from_theirs, "object", "objects"), bold(THEIRS)),
            ]),
            Line::from(vec![
                Span::styled(" Same on both:", dim()),
                Span::styled(format!(" {}", plural(s.same, "object", "objects")), fg(OK)),
            ]),
        ];
        let flags = s.flags;
        if flags.ours != flags.theirs {
            let changed = |side: PackageFlags| {
                if side == flags.written {
                    bold(OK)
                } else {
                    dim()
                }
            };
            lines.push(Line::from(vec![
                Span::styled(" Package flags: ", dim()),
                Span::styled(crate::write::Flags::describe(flags.written), bold(OK)),
            ]));
            lines.push(Line::from(vec![
                Span::styled("   ours: ", fg(OURS)),
                Span::styled(
                    crate::write::Flags::describe(flags.ours),
                    changed(flags.ours),
                ),
                Span::styled("   theirs: ", fg(THEIRS)),
                Span::styled(
                    crate::write::Flags::describe(flags.theirs),
                    changed(flags.theirs),
                ),
            ]));
        }
        if open.is_empty()
            && let Some(side) = s.whole
        {
            let (name, own) = match side {
                Side::Ours => ("ours", flags.ours),
                Side::Theirs => ("theirs", flags.theirs),
            };
            let text = if own == flags.written {
                format!(" Everything comes from {name}: {name}' file is written as it is.")
            } else {
                format!(
                    " Everything comes from {name}: {name}' file is written as it is, with the flags above."
                )
            };
            lines.push(Line::from(Span::styled(text, fg(OK))));
        }
        if !s.left_out.is_empty() {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!(
                    " Left out ({}): packages that import them, on either branch, can't be checked here",
                    s.left_out.len()
                ),
                fg(WARN),
            )));
            for reference in s.left_out.iter().take(12) {
                lines.push(Line::from(Span::styled(format!("   {reference}"), dim())));
            }
            if s.left_out.len() > 12 {
                lines.push(Line::from(Span::styled(
                    format!("   and {} more", s.left_out.len() - 12),
                    dim(),
                )));
            }
        }
        if !open.is_empty() {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!(
                    " {} open: choose a side for each (c goes to the next)",
                    plural(open.len(), "conflict is", "conflicts are")
                ),
                bold(BAD),
            )));
            for &o in open.iter().take(12) {
                lines.push(Line::from(Span::styled(
                    format!("   {}", self.merge.objects[o].reference()),
                    fg(BAD),
                )));
            }
        }
        if !self.broken.is_empty() {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!(
                    " {} would break (b goes to the next):",
                    plural(self.broken.len(), "reference", "references")
                ),
                bold(BAD),
            )));
            for b in self.broken.iter().take(12) {
                lines.push(Line::from(Span::styled(
                    format!("   {} → {}", b.from_reference, b.to_reference),
                    fg(BAD),
                )));
            }
        }
        if self.merge.is_map && s.from_ours > 0 && s.from_theirs > 0 && s.whole.is_none() {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                " It's a map with changes from both sides: open it in UnrealEd, rebuild (lighting, paths, BSP) and save before committing.",
                fg(WARN),
            )));
        }
        lines.push(Line::from(""));
        if self.writable() {
            lines.push(Line::from(vec![
                Span::styled(" y", style::key()),
                Span::styled(" writes it  ", dim()),
                Span::styled("Esc", style::key()),
                Span::styled(" goes back", dim()),
            ]));
        } else {
            lines.push(Line::from(Span::styled(
                " Nothing is written until these are settled.",
                dim(),
            )));
        }
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((scroll as u16, 0)),
            inner,
        );
    }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::glob;

    #[test]
    fn globs_match_parts_and_wildcards() {
        assert!(glob("light", "Light12"));
        assert!(glob("Light*", "Light12"));
        assert!(glob("L?ght1?", "Light12"));
        assert!(!glob("Light?", "Light12"));
        assert!(glob("*mine*", "DHMinefield3"));
    }
}
