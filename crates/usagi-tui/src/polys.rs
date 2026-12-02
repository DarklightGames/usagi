//! A `Polys` object (a brush's polygons) in the details pane: a summary,
//! then each polygon, which folds open to its fields and vertices.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use crossterm::event::KeyEvent;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::Paragraph;
use usagi_runtime::usagi_pkg::{ObjectRef, Package, Poly, Polys, Scope, Vector};

use crate::details::Action;
use crate::fold::{Build, FoldList, Row};
use crate::ui::{DIM, HEADING};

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
pub fn position(v: Vector) -> String {
    format!("({:.1}, {:.1}, {:.1})", v.x, v.y, v.z)
}

/// A direction, to a thousandth.
pub fn direction(v: Vector) -> String {
    format!("({:.3}, {:.3}, {:.3})", v.x, v.y, v.z)
}

pub struct PolysDetails {
    title: String,
    summary: Vec<String>,
    list: FoldList,
}

impl PolysDetails {
    /// A `Polys` object's polygons; why they can't be read, if they can't.
    pub fn new(scope: &Scope) -> Result<PolysDetails, String> {
        let package = Arc::clone(&scope.package);
        let start = package
            .native_start(scope.export)
            .map_err(|e| e.to_string())?;
        let (polys, _) = package
            .read_native::<Polys>(scope.export, start)
            .map_err(|e| e.to_string())?;
        let title = package.reference(ObjectRef::Export(scope.export));
        let summary = summary(&package, &polys.polys);
        let build: Build = Box::new(move |open| rows(&package, &polys.polys, open));
        Ok(PolysDetails {
            title,
            summary,
            // The first polygon open, to show what's in one.
            list: FoldList::new(build, ["p0".to_string(), "v0".to_string()]),
        })
    }

    pub fn key(&mut self, key: KeyEvent) -> Action {
        self.list.key(key)
    }

    pub fn find(&mut self, query: &str, here: bool) -> bool {
        self.list.find(query, here)
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect) {
        let header_height = 1 + self.summary.len() as u16;
        let [header, list] =
            Layout::vertical([Constraint::Length(header_height), Constraint::Fill(1)]).areas(area);
        let mut lines = vec![Line::styled(self.title.clone(), HEADING)];
        lines.extend(self.summary.iter().map(|l| Line::styled(l.clone(), DIM)));
        frame.render_widget(Paragraph::new(lines), header);
        self.list.draw(frame, list);
    }
}

/// The rows of the polygons: each one, and if it's open, its fields and
/// its vertices.
fn rows(package: &Package, polys: &[Poly], open: &HashSet<String>) -> Vec<Row> {
    let reference = |object: ObjectRef| (package.reference(object), package.full_path(object));
    let mut rows = Vec::new();
    for (i, poly) in polys.iter().enumerate() {
        let id = format!("p{}", i);
        let (material, material_path) = reference(poly.material);
        rows.push(
            Row::new(
                0,
                format!("[{}]", i),
                format!("{} vertices  {}", poly.vertices.len(), material),
            )
            .folding(id.clone()),
        );
        if !open.contains(&id) {
            continue;
        }
        rows.push(Row::new(1, "Normal", direction(poly.normal)));
        rows.push(Row::new(1, "Base", position(poly.base)));
        rows.push(Row::new(1, "TextureU", direction(poly.texture_u)));
        rows.push(Row::new(1, "TextureV", direction(poly.texture_v)));
        rows.push(Row::new(1, "Flags", poly_flags(poly.flags)));
        rows.push(Row::new(1, "Material", material).refers(material_path));
        let (actor, actor_path) = reference(poly.actor);
        rows.push(Row::new(1, "Actor", actor).refers(actor_path));
        let item_name = package.name(poly.item_name.0 as usize);
        if item_name != "None" {
            rows.push(Row::new(1, "ItemName", item_name));
        }
        rows.push(Row::new(1, "iLink", poly.link.to_string()));
        rows.push(Row::new(1, "iBrushPoly", poly.brush_poly.to_string()));
        if let Some(scale) = poly.light_map_scale {
            rows.push(Row::new(1, "LightMapScale", scale.to_string()));
        }
        if let Some((u, v)) = poly.pan {
            rows.push(Row::new(1, "Pan", format!("{}, {}", u as i16, v as i16)));
        }
        let vertices = format!("v{}", i);
        rows.push(
            Row::new(1, "Vertices", format!("({})", poly.vertices.len())).folding(vertices.clone()),
        );
        if open.contains(&vertices) {
            for (k, vertex) in poly.vertices.iter().enumerate() {
                rows.push(Row::new(2, format!("[{}]", k), position(*vertex)));
            }
        }
    }
    rows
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
