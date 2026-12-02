//! A `Polys` object (a brush's polygons) in the details pane: a summary,
//! then each polygon, which folds open to its fields and vertices.

use std::collections::{BTreeMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row as TableRow, Table, TableState};
use usagi_runtime::usagi_pkg::{ObjectRef, Package, Poly, Polys, Scope, Vector};

use crate::details::{Action, find_in, movement};
use crate::ui::{DIM, HEADING, SELECTED};

/// `PF_` flags' names (`EPolyFlags`, `Engine/Inc/UnObj.h`). Some bits have
/// two names, for the game and for the editor.
const POLY_FLAGS: &[(u32, &str)] = &[
    (0x0000_0001, "Invisible"),
    (0x0000_0002, "Masked"),
    (0x0000_0004, "Translucent"),
    (0x0000_0008, "NotSolid"),
    (0x0000_0010, "Environment"),
    (0x0000_0020, "Semisolid"),
    (0x0000_0040, "Modulated"),
    (0x0000_0080, "FakeBackdrop"),
    (0x0000_0100, "TwoSided"),
    (0x0000_0800, "NoSmooth"),
    (0x0000_1000, "AlphaTexture"),
    (0x0000_4000, "Flat"),
    (0x0001_0000, "NoMerge"),
    (0x0002_0000, "NoZTest"),
    (0x0004_0000, "Additive"),
    (0x0010_0000, "SpecialLit"),
    (0x0020_0000, "Wireframe"),
    (0x0040_0000, "Unlit"),
    (0x0100_0000, "Memorized"),
    (0x0200_0000, "Selected"),
    (0x0400_0000, "Portal"),
    (0x0800_0000, "AntiPortal"),
    (0x2000_0000, "Mirrored/Subtractive"),
    (0x4000_0000, "FlatShaded/EdProcessed"),
    (0x8000_0000, "EdCut/Occlude"),
];

/// Polygon flags as their names, and any bit with none in hex.
pub fn poly_flags(flags: u32) -> String {
    let mut known = 0;
    let mut words: Vec<String> = Vec::new();
    for &(bit, name) in POLY_FLAGS {
        if flags & bit != 0 {
            words.push(name.to_string());
            known |= bit;
        }
    }
    if flags & !known != 0 {
        words.push(format!("0x{:08X}", flags & !known));
    }
    if words.is_empty() {
        "none".to_string()
    } else {
        words.join(" ")
    }
}

/// A position, to a tenth of a unit.
fn position(v: Vector) -> String {
    format!("({:.1}, {:.1}, {:.1})", v.x, v.y, v.z)
}

/// A direction, to a thousandth.
fn direction(v: Vector) -> String {
    format!("({:.3}, {:.3}, {:.3})", v.x, v.y, v.z)
}

/// What folds open: a polygon, or its vertices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Fold {
    Poly(usize),
    Vertices(usize),
}

/// A row of the list.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    depth: usize,
    name: String,
    value: String,
    fold: Option<Fold>,
    open: bool,
    /// The object it refers to, by path, if it's one.
    target: Option<String>,
}

pub struct PolysDetails {
    title: String,
    summary: Vec<String>,
    polys: Vec<Poly>,
    /// Each polygon's actor and material, as references and as paths.
    refs: Vec<[(String, Option<String>); 2]>,
    item_names: Vec<String>,
    open: HashSet<Fold>,
    rows: Vec<Row>,
    state: TableState,
}

impl PolysDetails {
    /// A `Polys` object's polygons; why they can't be read, if they can't.
    pub fn new(scope: &Scope) -> Result<PolysDetails, String> {
        let package = &scope.package;
        let start = package
            .native_start(scope.export)
            .map_err(|e| e.to_string())?;
        let (polys, _) = package
            .read_native::<Polys>(scope.export, start)
            .map_err(|e| e.to_string())?;
        let reference = |object: ObjectRef| (package.reference(object), package.full_path(object));
        let refs = polys
            .polys
            .iter()
            .map(|p| [reference(p.actor), reference(p.material)])
            .collect();
        let item_names = polys
            .polys
            .iter()
            .map(|p| package.name(p.item_name.0 as usize).to_string())
            .collect();
        let mut details = PolysDetails {
            title: package.reference(ObjectRef::Export(scope.export)),
            summary: summary(package, &polys.polys),
            polys: polys.polys,
            refs,
            item_names,
            // The first polygon open, to show what's in one.
            open: [Fold::Poly(0), Fold::Vertices(0)].into(),
            rows: Vec::new(),
            state: TableState::default().with_selected(Some(0)),
        };
        details.relist();
        Ok(details)
    }

    /// Works the rows out again, keeping the selected one selected.
    fn relist(&mut self) {
        let selected = self
            .state
            .selected()
            .and_then(|i| self.rows.get(i))
            .cloned();
        self.rows = Vec::new();
        for (i, poly) in self.polys.iter().enumerate() {
            let open = self.open.contains(&Fold::Poly(i));
            let [actor, material] = &self.refs[i];
            self.rows.push(Row {
                depth: 0,
                name: format!("[{}]", i),
                value: format!("{} vertices  {}", poly.vertices.len(), material.0),
                fold: Some(Fold::Poly(i)),
                open,
                target: None,
            });
            if !open {
                continue;
            }
            let field = |name: &str, value: String| Row {
                depth: 1,
                name: name.to_string(),
                value,
                fold: None,
                open: false,
                target: None,
            };
            self.rows.push(field("Normal", direction(poly.normal)));
            self.rows.push(field("Base", position(poly.base)));
            self.rows.push(field("TextureU", direction(poly.texture_u)));
            self.rows.push(field("TextureV", direction(poly.texture_v)));
            self.rows.push(field("Flags", poly_flags(poly.flags)));
            for (name, (text, path)) in [("Material", material), ("Actor", actor)] {
                self.rows.push(Row {
                    target: path.clone(),
                    ..field(name, text.clone())
                });
            }
            if self.item_names[i] != "None" {
                self.rows
                    .push(field("ItemName", self.item_names[i].clone()));
            }
            self.rows.push(field("iLink", poly.link.to_string()));
            self.rows
                .push(field("iBrushPoly", poly.brush_poly.to_string()));
            if let Some(scale) = poly.light_map_scale {
                self.rows.push(field("LightMapScale", format!("{}", scale)));
            }
            if let Some((u, v)) = poly.pan {
                self.rows
                    .push(field("Pan", format!("{}, {}", u as i16, v as i16)));
            }
            let vertices_open = self.open.contains(&Fold::Vertices(i));
            self.rows.push(Row {
                fold: Some(Fold::Vertices(i)),
                open: vertices_open,
                ..field("Vertices", format!("({})", poly.vertices.len()))
            });
            if vertices_open {
                for (k, vertex) in poly.vertices.iter().enumerate() {
                    self.rows.push(Row {
                        depth: 2,
                        ..field(&format!("[{}]", k), position(*vertex))
                    });
                }
            }
        }
        let row = selected
            .and_then(|old| {
                self.rows
                    .iter()
                    .position(|r| r.fold.is_some() && r.fold == old.fold)
            })
            .or(self.state.selected())
            .map(|r| r.min(self.rows.len().saturating_sub(1)));
        self.state.select(row);
    }

    fn selected(&self) -> Option<&Row> {
        self.rows.get(self.state.selected()?)
    }

    fn set_open(&mut self, open: bool) {
        let Some(fold) = self.selected().and_then(|r| r.fold) else {
            return;
        };
        if open {
            self.open.insert(fold);
        } else {
            self.open.remove(&fold);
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
        let header_height = 1 + self.summary.len() as u16;
        let [header, list, footer] = Layout::vertical([
            Constraint::Length(header_height),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(area);
        let mut lines = vec![Line::styled(self.title.clone(), HEADING)];
        lines.extend(self.summary.iter().map(|l| Line::styled(l.clone(), DIM)));
        frame.render_widget(Paragraph::new(lines), header);
        let height = list.height as usize;
        let selected = self.state.selected().unwrap_or(0);
        let offset = crate::tree::scroll(self.state.offset(), selected, height);
        *self.state.offset_mut() = offset;
        let rows = self.rows.iter().skip(offset).take(height).map(|row| {
            let marker = match (row.fold, row.open) {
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
            Table::new(rows, [Constraint::Length(18), Constraint::Fill(1)])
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

/// What a brush's polygons come to: how many, their bounds, and their
/// materials, the commonest first.
fn summary(package: &Package, polys: &[Poly]) -> Vec<String> {
    let vertices: Vec<Vector> = polys
        .iter()
        .flat_map(|p| p.vertices.iter().copied())
        .collect();
    let mut lines = vec![format!(
        "{} polygon{}, {} vertices",
        polys.len(),
        if polys.len() == 1 { "" } else { "s" },
        vertices.len()
    )];
    if let Some(first) = vertices.first() {
        let (mut min, mut max) = (*first, *first);
        for v in &vertices {
            min = Vector {
                x: min.x.min(v.x),
                y: min.y.min(v.y),
                z: min.z.min(v.z),
            };
            max = Vector {
                x: max.x.max(v.x),
                y: max.y.max(v.y),
                z: max.z.max(v.z),
            };
        }
        lines.push(format!("bounds {} – {}", position(min), position(max)));
    }
    let mut materials: BTreeMap<String, usize> = BTreeMap::new();
    for poly in polys {
        *materials
            .entry(package.reference(poly.material))
            .or_default() += 1;
    }
    if !materials.is_empty() {
        let mut counts: Vec<(String, usize)> = materials.into_iter().collect();
        counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let text: Vec<String> = counts
            .iter()
            .map(|(m, n)| format!("{} ×{}", m, n))
            .collect();
        lines.push(format!("materials  {}", text.join(", ")));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_names() {
        assert_eq!(poly_flags(0), "none");
        assert_eq!(poly_flags(0x0000_0101), "Invisible TwoSided");
        assert_eq!(poly_flags(0x2000_0000), "Mirrored/Subtractive");
        // Bits with no name.
        assert_eq!(poly_flags(0x0000_0201), "Invisible 0x00000200");
    }

    #[test]
    fn numbers() {
        let v = Vector {
            x: 1262.7296,
            y: -1742.9314,
            z: 0.0,
        };
        assert_eq!(position(v), "(1262.7, -1742.9, 0.0)");
        assert_eq!(direction(v), "(1262.730, -1742.931, 0.000)");
    }
}
