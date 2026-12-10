//! The details pane: what's selected, in full. A package's summary and
//! tables, or an object's or a class's properties and preview.

use std::collections::HashSet;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line as TextLine, Span};
use ratatui::widgets::{Cell, Paragraph, Row as TableRow, Table, TableState, Tabs, Wrap};
use usagi_runtime::Type;
use usagi_runtime::usagi_pkg::{ObjectRef, Package, Scope};

use crate::data::{Data, class_path};
use crate::meshes::{self, Tabbed};
use crate::model::{self, Filter, Line, Properties};
use crate::polys::PolysDetails;
use crate::preview::{self, Preview};
use crate::text::TextDetails;
use crate::ui::{DIM, HEADING, SELECTED};

/// What a key in the details pane asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    /// Show the object at this path (`Package.Group.Name`).
    Open(String),
    /// Play this sound, or stop it if it's playing.
    Play(Vec<u8>),
}

/// The sub-tabs of a package's details.
const PACKAGE_TABS: [&str; 4] = ["Summary", "Names", "Imports", "Exports"];

pub enum Details {
    /// Nothing to show, and why.
    Empty(String),
    Package(Box<PackageDetails>),
    Object(Box<ObjectDetails>),
    /// A `TextBuffer`'s text.
    Text(Box<TextDetails>),
    /// A brush's polygons.
    Polys(Box<PolysDetails>),
    /// A skeletal mesh's or an animation's native data, as tabs.
    Tabbed(Box<Tabbed>),
}

pub struct PackageDetails {
    pub package: Arc<Package>,
    summary: Vec<(String, String)>,
    tables: [model::Table; 3],
    tab: usize,
    states: [TableState; 3],
}

pub struct ObjectDetails {
    pub scope: Scope,
    /// The properties, or why they can't be shown.
    properties: Result<Properties, String>,
    /// What's known instead, if they can't.
    fallback: Vec<String>,
    lines: Vec<Line>,
    /// The rows that are open, by path.
    open: HashSet<model::Path>,
    filter: Filter,
    t3d: bool,
    state: TableState,
    t3d_scroll: u16,
    preview: Option<Result<Preview, String>>,
    /// The texture as it was last drawn, and the size it was drawn for.
    drawn: Option<((u16, u16), Vec<TextLine<'static>>)>,
    /// Whether the preview tab is showing.
    previewing: bool,
}

impl Details {
    pub fn package(package: Arc<Package>, file: &str) -> Details {
        let summary = model::summary(&package, file);
        let tables = [
            model::names(&package),
            model::imports(&package),
            model::exports(&package),
        ];
        Details::Package(Box::new(PackageDetails {
            package,
            summary,
            tables,
            tab: 0,
            states: Default::default(),
        }))
    }

    /// What kind of view it is, for remembering which of its tabs is
    /// showing from one object to the next; `None` if it has no tabs.
    pub fn tab_kind(&self) -> Option<String> {
        match self {
            Details::Package(_) => Some("package".to_string()),
            Details::Object(o) if o.preview.is_some() => Some(format!(
                "object {}",
                class_path(&o.scope.package, o.scope.export)
            )),
            Details::Tabbed(t) => Some(format!("tabbed {}", t.kind)),
            _ => None,
        }
    }

    /// The tab showing (0 if there are none).
    pub fn tab(&self) -> usize {
        match self {
            Details::Package(p) => p.tab,
            Details::Object(o) => usize::from(o.previewing),
            Details::Tabbed(t) => t.tab(),
            _ => 0,
        }
    }

    /// Shows a tab, as far as there's one.
    pub fn set_tab(&mut self, tab: usize) {
        match self {
            Details::Package(p) => p.tab = tab.min(PACKAGE_TABS.len() - 1),
            Details::Object(o) if o.preview.is_some() => o.previewing = tab > 0,
            Details::Tabbed(t) => t.set_tab(tab),
            _ => {}
        }
    }

    /// Which properties the table shows, if it's an object's or class's.
    pub fn property_filter(&self) -> Option<Filter> {
        match self {
            Details::Object(o) => Some(o.filter),
            Details::Tabbed(t) => t.property_filter(),
            _ => None,
        }
    }

    /// An object's or class's details, showing the properties `filter`
    /// chooses.
    pub fn object(data: &Data, scope: Scope, filter: Filter) -> Details {
        let class = class_path(&scope.package, scope.export);
        if class.eq_ignore_ascii_case("Engine.Polys") {
            return match PolysDetails::new(&scope) {
                Ok(polys) => Details::Polys(Box::new(polys)),
                Err(why) => Details::Empty(format!(
                    "{} can't be read: {}",
                    scope.package.reference(ObjectRef::Export(scope.export)),
                    why
                )),
            };
        }
        let tabbed = if class.eq_ignore_ascii_case("Engine.SkeletalMesh") {
            Some(meshes::skeletal_mesh(data, &scope, filter))
        } else if class.eq_ignore_ascii_case("Engine.MeshAnimation") {
            Some(meshes::mesh_animation(data, &scope, filter))
        } else if class.eq_ignore_ascii_case("Engine.Model") {
            Some(meshes::model(data, &scope, filter))
        } else if class.eq_ignore_ascii_case("Engine.KMeshProps") {
            Some(meshes::karma(data, &scope, filter))
        } else if class.eq_ignore_ascii_case("Engine.StaticMesh") {
            Some(meshes::static_mesh(data, &scope, filter))
        } else if class.eq_ignore_ascii_case("Engine.StaticMeshInstance") {
            Some(meshes::static_mesh_instance(data, &scope, filter))
        } else if class.eq_ignore_ascii_case("Engine.ConvexVolume") {
            Some(meshes::convex_volume(data, &scope, filter))
        } else if class.eq_ignore_ascii_case("Engine.VertMesh") {
            Some(meshes::vert_mesh(data, &scope, filter))
        } else if class.eq_ignore_ascii_case("Engine.TerrainSector") {
            Some(meshes::terrain_sector(&scope))
        } else if class.eq_ignore_ascii_case("Core.Function")
            || class.eq_ignore_ascii_case("Core.State")
        {
            Some(crate::code::code(data, &scope, filter))
        } else {
            None
        };
        if let Some(tabbed) = tabbed {
            return match tabbed {
                Ok(mut tabbed) => {
                    tabbed.kind = class;
                    Details::Tabbed(Box::new(tabbed))
                }
                Err(why) => Details::Empty(format!(
                    "{} can't be read: {}",
                    scope.package.reference(ObjectRef::Export(scope.export)),
                    why
                )),
            };
        }
        if class.eq_ignore_ascii_case("Core.TextBuffer") {
            return match TextDetails::new(&scope) {
                Ok(text) => Details::Text(Box::new(text)),
                Err(why) => Details::Empty(format!(
                    "{} can't be read: {}",
                    scope.package.reference(ObjectRef::Export(scope.export)),
                    why
                )),
            };
        }
        Details::properties(data, scope, filter)
    }

    /// An object's or class's properties, as a table, whatever its class.
    pub fn properties(data: &Data, scope: Scope, filter: Filter) -> Details {
        let properties = model::object_properties(data, &scope);
        let preview = properties
            .as_ref()
            .ok()
            .and_then(|p| preview::preview(data, &scope, &p.values));
        let fallback = match &properties {
            Ok(_) => Vec::new(),
            Err(_) => model::fallback(data, &scope),
        };
        let mut details = ObjectDetails {
            scope,
            properties,
            fallback,
            lines: Vec::new(),
            open: HashSet::new(),
            filter,
            t3d: false,
            state: TableState::default(),
            t3d_scroll: 0,
            preview,
            drawn: None,
            // A texture opens on its picture.
            previewing: false,
        };
        details.previewing = matches!(details.preview, Some(Ok(Preview::Texture(_))));
        details.relist();
        Details::Object(Box::new(details))
    }

    pub fn key(&mut self, key: KeyEvent) -> Action {
        match self {
            Details::Empty(_) => Action::None,
            Details::Text(t) => {
                t.key(key);
                Action::None
            }
            Details::Polys(p) => p.key(key),
            Details::Tabbed(t) => t.key(key),
            Details::Package(p) => p.key(key),
            Details::Object(o) => o.key(key),
        }
    }

    /// Selects the next row, wrapping round, that matches `query` (see
    /// [`find_in`]): a property by its name, a table's row by any cell.
    pub fn find(&mut self, query: &str, here: bool) -> bool {
        match self {
            Details::Empty(_) => false,
            Details::Text(t) => t.find(query, here),
            Details::Polys(p) => p.find(query, here),
            Details::Tabbed(t) => t.find(query, here),
            Details::Package(p) if p.tab > 0 => {
                let rows = &p.tables[p.tab - 1].rows;
                let state = &mut p.states[p.tab - 1];
                let found = find_in(rows.len(), state.selected(), here, query, |i| {
                    rows[i].clone()
                });
                if found.is_some() {
                    state.select(found);
                }
                found.is_some()
            }
            Details::Package(_) => false,
            Details::Object(o) => {
                let lines = &o.lines;
                let found = find_in(
                    lines.len(),
                    o.state.selected(),
                    here,
                    query,
                    |i| match &lines[i] {
                        Line::Row(row) => vec![row.name.clone()],
                        Line::Category(_) => Vec::new(),
                    },
                );
                if found.is_some() {
                    o.state.select(found);
                }
                found.is_some()
            }
        }
    }

    /// What it shows, for the pane's title: `Class'Package.Name'`.
    pub fn title(&self) -> Option<String> {
        match self {
            Details::Empty(_) => None,
            Details::Package(p) => Some(format!("Package'{}'", p.package.name)),
            Details::Object(o) => Some(match &o.properties {
                Ok(properties) => properties.title.clone(),
                Err(_) => o.scope.package.reference(ObjectRef::Export(o.scope.export)),
            }),
            Details::Text(t) => Some(t.title.clone()),
            Details::Polys(p) => Some(p.title.clone()),
            Details::Tabbed(t) => Some(t.title.clone()),
        }
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect) {
        match self {
            Details::Empty(why) => {
                frame.render_widget(Paragraph::new(why.as_str()).style(DIM), area);
            }
            Details::Package(p) => p.draw(frame, area),
            Details::Object(o) => o.draw(frame, area),
            Details::Text(t) => t.draw(frame, area),
            Details::Polys(p) => p.draw(frame, area),
            Details::Tabbed(t) => t.draw(frame, area),
        }
    }

    /// The keys it takes, for the status line.
    pub fn hints(&self) -> &'static str {
        match self {
            Details::Empty(_) => "",
            Details::Text(_) => "↑↓ PgUp PgDn scroll  ←→ sideways  / find",
            Details::Polys(_) => "←→ fold  Enter follow  / find",
            Details::Tabbed(t) => t.hints(),
            Details::Package(_) => "[ ] tab  Enter go to",
            Details::Object(o) if o.preview.is_some() => {
                "[ ] tab  ←→ fold  t T3D  a filter  Enter follow  Space play"
            }
            Details::Object(_) => "←→ fold  t T3D  a filter  Enter follow",
        }
    }
}

/// Moves a table's selection by `delta` rows within `len`.
fn move_in(state: &mut TableState, len: usize, delta: isize) {
    if len == 0 {
        return;
    }
    let current = state.selected().unwrap_or(0);
    state.select(Some(current.saturating_add_signed(delta).min(len - 1)));
}

/// The next of `len` rows after `selected` (or from it, with `here`),
/// wrapping round, one of whose `texts` is `query` in any case; or failing
/// that, starts with it; or failing that, contains it.
pub fn find_in(
    len: usize,
    selected: Option<usize>,
    here: bool,
    query: &str,
    texts: impl Fn(usize) -> Vec<String>,
) -> Option<usize> {
    if query.is_empty() || len == 0 {
        return None;
    }
    let query = query.to_lowercase();
    let start = selected.map_or(0, |s| if here { s } else { s + 1 });
    let order = || (0..len).map(|k| (start + k) % len);
    let matches =
        |i: usize, test: &dyn Fn(&str) -> bool| texts(i).iter().any(|t| test(&t.to_lowercase()));
    order()
        .find(|&i| matches(i, &|t| t == query))
        .or_else(|| order().find(|&i| matches(i, &|t| t.starts_with(&query))))
        .or_else(|| order().find(|&i| matches(i, &|t| t.contains(&query))))
}

/// How far a key moves a selection; `None` if it doesn't.
pub fn movement(key: KeyEvent) -> Option<isize> {
    match key.code {
        KeyCode::Up => Some(-1),
        KeyCode::Down => Some(1),
        KeyCode::PageUp => Some(-20),
        KeyCode::PageDown => Some(20),
        KeyCode::Home => Some(isize::MIN / 2),
        KeyCode::End => Some(isize::MAX / 2),
        _ => None,
    }
}

impl PackageDetails {
    fn key(&mut self, key: KeyEvent) -> Action {
        if let Some(delta) = movement(key) {
            if self.tab > 0 {
                let len = self.tables[self.tab - 1].rows.len();
                move_in(&mut self.states[self.tab - 1], len, delta);
            }
            return Action::None;
        }
        match key.code {
            KeyCode::Char(']') => self.tab = (self.tab + 1) % PACKAGE_TABS.len(),
            KeyCode::Char('[') => {
                self.tab = (self.tab + PACKAGE_TABS.len() - 1) % PACKAGE_TABS.len()
            }
            KeyCode::Enter if self.tab >= 2 => {
                let state = &self.states[self.tab - 1];
                if let Some(row) = state.selected() {
                    let object = if self.tab == 2 {
                        ObjectRef::Import(row)
                    } else {
                        ObjectRef::Export(row)
                    };
                    if let Some(path) = self.package.full_path(object) {
                        return Action::Open(path);
                    }
                }
            }
            _ => {}
        }
        Action::None
    }

    fn draw(&mut self, frame: &mut Frame, area: Rect) {
        let [tabs, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
        frame.render_widget(
            Tabs::new(PACKAGE_TABS)
                .select(self.tab)
                .highlight_style(SELECTED),
            tabs,
        );
        if self.tab == 0 {
            let lines: Vec<TextLine> = self
                .summary
                .iter()
                .map(|(label, value)| {
                    TextLine::from(vec![
                        Span::styled(format!("{:<12}", label), DIM),
                        Span::raw(value.clone()),
                    ])
                })
                .collect();
            frame.render_widget(Paragraph::new(lines), body);
            return;
        }
        let table = &self.tables[self.tab - 1];
        draw_table(frame, body, table, &mut self.states[self.tab - 1]);
    }
}

fn draw_table(frame: &mut Frame, area: Rect, table: &model::Table, state: &mut TableState) {
    let widths: Vec<Constraint> = table
        .headings
        .iter()
        .map(|&h| match h {
            "#" => Constraint::Length(6),
            "object" | "name" => Constraint::Fill(3),
            "flags" => Constraint::Fill(2),
            "size" => Constraint::Length(9),
            _ => Constraint::Fill(1),
        })
        .collect();
    // Only the rows that can be on screen are built: tables can be long.
    let height = area.height.saturating_sub(1) as usize;
    let selected = state.selected().unwrap_or(0);
    let offset = crate::tree::scroll(state.offset(), selected, height);
    let rows = table.rows[offset.min(table.rows.len())..]
        .iter()
        .take(height)
        .map(|cells| TableRow::new(cells.iter().map(|c| Cell::from(c.as_str()))));
    let mut window = TableState::default().with_selected(state.selected().map(|s| s - offset));
    *state.offset_mut() = offset;
    frame.render_stateful_widget(
        Table::new(rows, widths)
            .header(TableRow::new(table.headings.iter().copied()).style(HEADING))
            .row_highlight_style(SELECTED),
        area,
        &mut window,
    );
}

impl ObjectDetails {
    /// Works the table's lines out again, keeping the same row selected if
    /// it's still there.
    fn relist(&mut self) {
        let selected = self.selected_row().map(|row| row.path.clone());
        self.lines = match &self.properties {
            Ok(properties) => properties.lines(self.filter, &self.open),
            Err(_) => Vec::new(),
        };
        let row = selected
            .and_then(|path| {
                self.lines
                    .iter()
                    .position(|l| matches!(l, Line::Row(row) if row.path == path))
            })
            .or_else(|| self.lines.iter().position(|l| matches!(l, Line::Row(_))));
        let offset = self.state.offset();
        self.state = TableState::default().with_selected(row);
        *self.state.offset_mut() = offset;
    }

    /// Opens or folds the selected row, if it has parts.
    fn set_open(&mut self, open: bool) {
        let Some(row) = self.selected_row() else {
            return;
        };
        if !row.parts {
            return;
        }
        let path = row.path.clone();
        if open {
            self.open.insert(path);
        } else {
            self.open.remove(&path);
        }
        self.relist();
    }

    /// Right: opens the selected row, or if it's open, moves into it.
    fn right(&mut self) {
        match self.selected_row() {
            Some(row) if row.open => move_in(&mut self.state, self.lines.len(), 1),
            Some(_) => self.set_open(true),
            None => {}
        }
    }

    /// Left: folds the selected row, or if it's folded, moves to the row
    /// it's in.
    fn left(&mut self) {
        let Some(row) = self.selected_row() else {
            return;
        };
        if row.open {
            self.set_open(false);
            return;
        }
        let depth = row.depth;
        let here = self.state.selected().unwrap_or(0);
        let parent = (0..here)
            .rev()
            .find(|&i| matches!(&self.lines[i], Line::Row(r) if r.depth < depth));
        if depth > 0 && parent.is_some() {
            self.state.select(parent);
        }
    }

    fn selected_row(&self) -> Option<&model::Row> {
        match self.lines.get(self.state.selected()?)? {
            Line::Row(row) => Some(row),
            Line::Category(_) => None,
        }
    }

    fn key(&mut self, key: KeyEvent) -> Action {
        if let Some(delta) = movement(key) {
            if self.t3d && !self.previewing {
                self.t3d_scroll =
                    (i64::from(self.t3d_scroll) + delta as i64).clamp(0, 10_000) as u16;
            } else {
                move_in(&mut self.state, self.lines.len(), delta);
            }
            return Action::None;
        }
        match key.code {
            KeyCode::Char('[') | KeyCode::Char(']') if self.preview.is_some() => {
                self.previewing = !self.previewing;
            }
            KeyCode::Char('t') => {
                self.t3d = !self.t3d;
                self.previewing = false;
            }
            KeyCode::Char('a') => {
                self.filter = self.filter.next();
                self.relist();
            }
            KeyCode::Right if !self.t3d && !self.previewing => self.right(),
            KeyCode::Left if !self.t3d && !self.previewing => self.left(),
            // Follows a reference; otherwise opens or folds.
            KeyCode::Enter => {
                let Some(row) = self.selected_row() else {
                    return Action::None;
                };
                if let Some(path) = row.value.as_ref().and_then(model::reference) {
                    return Action::Open(path.to_string());
                }
                let open = row.open;
                self.set_open(!open);
            }
            KeyCode::Char(' ') => {
                if let Some(Ok(Preview::Sound(sound))) = &self.preview {
                    return Action::Play(sound.audio.data.clone());
                }
            }
            _ => {}
        }
        Action::None
    }

    fn draw(&mut self, frame: &mut Frame, area: Rect) {
        let properties = match &self.properties {
            Ok(properties) => properties,
            Err(why) => {
                let mut lines = Vec::new();
                if self.fallback.is_empty() {
                    lines.push(TextLine::raw(why.clone()).red());
                } else {
                    lines.push(TextLine::styled(why.clone(), DIM));
                    lines.extend(self.fallback.iter().map(|l| TextLine::raw(l.clone())));
                }
                frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
                return;
            }
        };
        let header_height = properties.about.len() as u16;
        let tabs_height = u16::from(self.preview.is_some());
        let [header, tabs, body, footer] = Layout::vertical([
            Constraint::Length(header_height),
            Constraint::Length(tabs_height),
            Constraint::Fill(1),
            Constraint::Length(if self.previewing || self.t3d { 0 } else { 3 }),
        ])
        .areas(area);
        let lines: Vec<TextLine> = properties
            .about
            .iter()
            .map(|a| TextLine::styled(a.clone(), DIM))
            .collect();
        frame.render_widget(Paragraph::new(lines), header);
        if self.preview.is_some() {
            let titles = [if self.t3d { "T3D" } else { "Properties" }, "Preview"];
            frame.render_widget(
                Tabs::new(titles)
                    .select(usize::from(self.previewing))
                    .highlight_style(SELECTED),
                tabs,
            );
        }
        if self.previewing {
            self.draw_preview(frame, body);
        } else if self.t3d {
            let text: Vec<TextLine> = properties
                .t3d
                .iter()
                .map(|l| TextLine::raw(l.clone()))
                .collect();
            frame.render_widget(Paragraph::new(text).scroll((self.t3d_scroll, 0)), body);
        } else {
            self.draw_table(frame, body);
            self.draw_footer(frame, footer);
        }
    }

    fn draw_table(&mut self, frame: &mut Frame, area: Rect) {
        let [filter, table] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
        frame.render_widget(
            Paragraph::new(format!("showing {} properties (a)", self.filter.label())).style(DIM),
            filter,
        );
        let height = table.height as usize;
        let selected = self.state.selected().unwrap_or(0);
        let offset = crate::tree::scroll(self.state.offset(), selected, height);
        *self.state.offset_mut() = offset;
        let rows = self
            .lines
            .iter()
            .skip(offset)
            .take(height)
            .map(|line| match line {
                Line::Category(c) => TableRow::new([Cell::from(c.as_str())]).style(HEADING),
                Line::Row(row) => {
                    let layer = match row.layer {
                        Some(model::Layer::Own) => Span::styled(
                            model::Layer::Own.label(),
                            Style::default().add_modifier(Modifier::BOLD),
                        ),
                        Some(layer) => Span::styled(layer.label(), DIM),
                        None => Span::raw(""),
                    };
                    let marker = match (row.parts, row.open) {
                        (false, _) => "  ",
                        (true, false) => "▸ ",
                        (true, true) => "▾ ",
                    };
                    TableRow::new([
                        Cell::from(format!(
                            "{}{}{}",
                            "  ".repeat(row.depth + 1),
                            marker,
                            row.name
                        )),
                        Cell::from(value_line(row)),
                        Cell::from(layer),
                    ])
                }
            });
        let mut window =
            TableState::default().with_selected(self.state.selected().map(|s| s - offset));
        frame.render_stateful_widget(
            Table::new(
                rows,
                [
                    Constraint::Fill(2),
                    Constraint::Fill(3),
                    Constraint::Length(9),
                ],
            )
            .row_highlight_style(SELECTED),
            table,
            &mut window,
        );
    }

    /// The selected row's type; for a property, the class that declares
    /// it and its comment.
    fn draw_footer(&self, frame: &mut Frame, area: Rect) {
        let (Some(row), Ok(properties)) = (self.selected_row(), &self.properties) else {
            return;
        };
        let (property, unread) = properties.property(row.path.0);
        let ty = match (&row.ty, row.depth) {
            (Some(ty), _) => type_name(ty),
            // A static array.
            (None, 0) => format!("{}[{}]", type_name(&property.ty), property.array_dim),
            (None, _) => "static array".to_string(),
        };
        let mut about = vec![Span::raw(ty)];
        let mut lines = Vec::new();
        if row.depth == 0 {
            if let Some(declared_by) = &property.declared_by {
                about.push(Span::styled(format!("  declared by {}", declared_by), DIM));
            }
            if property.flags & usagi_runtime::CPF_EDIT_CONST != 0 {
                about.push(Span::styled("  editconst", DIM));
            }
            lines.push(TextLine::from(about));
            if let Some(comment) = &property.comment {
                lines.push(TextLine::styled(comment.clone(), DIM));
            }
            if let Some(why) = unread {
                lines.push(TextLine::styled(
                    format!("as stored, with its type from its tag: {}", why),
                    DIM,
                ));
            }
        } else {
            lines.push(TextLine::from(about));
        }
        if let Some(usagi_runtime::Value::Object(Some(object))) = &row.value {
            lines.push(TextLine::styled(format!("Enter: go to {}", object), DIM));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), area);
    }

    fn draw_preview(&mut self, frame: &mut Frame, area: Rect) {
        match &self.preview {
            Some(Ok(Preview::Texture(texture))) => {
                let [about, image] =
                    Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
                frame.render_widget(Paragraph::new(texture.about.as_str()).style(DIM), about);
                // Drawn again only when the size changes.
                let size = (image.width, image.height);
                if self.drawn.as_ref().is_none_or(|(drawn, _)| *drawn != size) {
                    let lines = preview::halfblocks(&texture.picture, size.0, size.1);
                    self.drawn = Some((size, lines));
                }
                let (_, lines) = self.drawn.as_ref().expect("just drawn");
                frame.render_widget(Paragraph::new(lines.clone()), image);
            }
            Some(Ok(Preview::Sound(sound))) => {
                let mut lines: Vec<TextLine> = sound
                    .about
                    .iter()
                    .map(|a| TextLine::raw(a.clone()))
                    .collect();
                lines.push(TextLine::styled("Space: play or stop", DIM));
                frame.render_widget(Paragraph::new(lines), area);
            }
            Some(Err(why)) => {
                frame.render_widget(
                    Paragraph::new(format!("it can't be previewed: {}", why))
                        .red()
                        .wrap(Wrap { trim: false }),
                    area,
                );
            }
            None => {}
        }
    }
}

/// A row's value: its text, after a block of its colour if it's a
/// `Color`.
fn value_line(row: &model::Row) -> TextLine<'_> {
    match row
        .value
        .as_ref()
        .zip(row.ty.as_ref())
        .and_then(|(v, t)| color_of(t, v))
    {
        Some(color) => TextLine::from(vec![
            Span::styled("██", Style::default().fg(color)),
            Span::raw(" "),
            Span::raw(row.text.as_str()),
        ]),
        None => TextLine::raw(row.text.as_str()),
    }
}

/// A value's colour, if it's a `Color` struct (`R`, `G` and `B` bytes).
pub fn color_of(ty: &Type, value: &usagi_runtime::Value) -> Option<ratatui::style::Color> {
    use usagi_runtime::Value;
    let (Type::Struct(layout), Value::Struct(slots)) = (ty, value) else {
        return None;
    };
    if !layout.name().eq_ignore_ascii_case("Color") {
        return None;
    }
    let byte = |name: &str| -> Option<u8> {
        let slot = layout.slot(layout.find(name)?, 0)?;
        match slots.get(slot)? {
            Value::Byte(b) => Some(*b),
            _ => None,
        }
    };
    Some(ratatui::style::Color::Rgb(
        byte("R")?,
        byte("G")?,
        byte("B")?,
    ))
}

/// A type as UnrealScript names it.
pub fn type_name(ty: &Type) -> String {
    match ty {
        Type::Byte(Some(e)) => format!("byte ({})", e.name),
        Type::Byte(None) => "byte".into(),
        Type::Int => "int".into(),
        Type::Bool => "bool".into(),
        Type::Float => "float".into(),
        Type::Object {
            meta_class: Some(meta),
            ..
        } => format!("class<{}>", meta),
        Type::Object {
            class: Some(class), ..
        } => class.clone(),
        Type::Object { .. } => "object".into(),
        Type::Name => "name".into(),
        Type::Str => "string".into(),
        Type::Delegate => "delegate".into(),
        Type::Pointer => "pointer".into(),
        Type::Map => "map".into(),
        Type::Array(inner) => format!("array<{}>", type_name(inner)),
        Type::Struct(layout) => format!("struct {}", layout.name()),
        Type::Unknown => "unknown type".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc as StdArc;
    use usagi_runtime::{Enum, Layout as RuntimeLayout};

    #[test]
    fn finding_rows() {
        let rows = ["Count", "bCounted", "Counter", "Other"];
        let texts = |i: usize| vec![rows[i].to_string()];
        assert_eq!(find_in(4, None, false, "count", texts), Some(0));
        assert_eq!(find_in(4, Some(0), false, "count", texts), Some(0));
        assert_eq!(find_in(4, Some(0), false, "counte", texts), Some(2));
        assert_eq!(find_in(4, Some(2), false, "unted", texts), Some(1));
        assert_eq!(find_in(4, Some(3), true, "other", texts), Some(3));
        assert_eq!(find_in(4, None, false, "", texts), None);
        assert_eq!(find_in(0, None, false, "x", texts), None);
        assert_eq!(find_in(4, None, false, "nothing", texts), None);
    }

    #[test]
    fn colors_have_a_swatch() {
        use usagi_runtime::{Property, Value};
        let byte = |name: &str| Property::new(name, 1, 0, Type::Byte(None));
        let layout = StdArc::new(RuntimeLayout::new(
            "Color",
            vec![byte("B"), byte("G"), byte("R"), byte("A")],
        ));
        let ty = Type::Struct(StdArc::clone(&layout));
        let value = Value::Struct(vec![
            Value::Byte(3),
            Value::Byte(2),
            Value::Byte(1),
            Value::Byte(255),
        ]);
        assert_eq!(
            color_of(&ty, &value),
            Some(ratatui::style::Color::Rgb(1, 2, 3))
        );
        let row = model::Row {
            path: (0, Vec::new()),
            depth: 0,
            name: "Tint".into(),
            text: "(B=3,G=2,R=1,A=255)".into(),
            layer: None,
            ty: Some(ty.clone()),
            value: Some(value),
            parts: true,
            open: false,
        };
        let line = value_line(&row);
        assert_eq!(line.spans[0].content, "██");
        assert_eq!(
            line.spans[0].style.fg,
            Some(ratatui::style::Color::Rgb(1, 2, 3))
        );
        assert_eq!(line.spans[2].content, "(B=3,G=2,R=1,A=255)");
        // Anything else is its text alone: another struct, a member that
        // isn't a byte, or no value.
        let other = StdArc::new(RuntimeLayout::new("Vector", Vec::new()));
        assert_eq!(
            color_of(&Type::Struct(other), &Value::Struct(Vec::new())),
            None
        );
        let odd = Value::Struct(vec![Value::Int(1); 4]);
        assert_eq!(color_of(&ty, &odd), None);
        assert_eq!(color_of(&Type::Int, &Value::Int(1)), None);
        let plain = model::Row {
            ty: None,
            value: None,
            ..row
        };
        assert_eq!(value_line(&plain).spans.len(), 1);
    }

    #[test]
    fn type_names() {
        let e = StdArc::new(Enum {
            name: "EMode".into(),
            values: Vec::new(),
        });
        assert_eq!(type_name(&Type::Byte(Some(e))), "byte (EMode)");
        assert_eq!(
            type_name(&Type::Array(Box::new(Type::Object {
                class: Some("Engine.Material".into()),
                meta_class: None,
            }))),
            "array<Engine.Material>"
        );
        assert_eq!(
            type_name(&Type::Object {
                class: Some("Core.Class".into()),
                meta_class: Some("Engine.Actor".into()),
            }),
            "class<Engine.Actor>"
        );
        let vector = StdArc::new(RuntimeLayout::new("Vector", Vec::new()));
        assert_eq!(type_name(&Type::Struct(vector)), "struct Vector");
        assert_eq!(type_name(&Type::OBJECT), "object");
    }
}
