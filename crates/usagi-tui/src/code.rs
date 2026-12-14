//! A function's or state's details: its code, disassembled, each statement
//! folding open to its operands; what it declares; and its properties.

use std::collections::HashSet;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use usagi_runtime::usagi_pkg::disasm::{self, Kind, Node, Options, Part, Target};
use usagi_runtime::usagi_pkg::{ObjectRef, Scope, diff};

use crate::data::Data;
use crate::details::Details;
use crate::fold::{Build, FoldList, Row};
use crate::meshes::{Tab, Tabbed};
use crate::model::Filter;

/// A function's or state's details: Code, Summary and Properties.
pub fn code(data: &Data, scope: &Scope, filter: Filter) -> Result<Tabbed, String> {
    let package = &scope.package;
    let structure = package
        .structure(scope.export)
        .map_err(|e| e.to_string())?
        .expect("a function or state");
    let natives = data.packages().natives(package);
    let options = Options { positions: true };
    let listing = disasm::disassemble(
        package,
        Some(scope.export),
        &structure.script,
        &natives,
        options,
    )
    .map_err(|e| e.to_string())?;
    let fields =
        diff::declaration(package, scope.export, &natives, options).map_err(|e| e.to_string())?;
    let about = match listing.statements.len() {
        0 => "no code".to_string(),
        1 => "1 statement".to_string(),
        n => format!("{} statements", n),
    };
    let statements = listing.statements;
    let code: Build = Box::new(move |open| {
        let mut rows = Vec::new();
        node_rows(&statements, 0, open, &mut rows);
        rows
    });
    let summary: Build = Box::new(move |_| {
        fields
            .iter()
            .map(|(name, value)| Row::new(0, name, value))
            .collect()
    });
    Ok(Tabbed {
        title: package.reference(ObjectRef::Export(scope.export)),
        about,
        tabs: vec![
            (
                "Code",
                Tab::List(FoldList::new(code, []).with_name_width(22)),
            ),
            ("Summary", Tab::List(FoldList::new(summary, []))),
            (
                "Properties",
                Tab::Properties(Box::new(Details::properties(data, scope.clone(), filter))),
            ),
        ],
        tab: 0,
        kind: String::new(),
    })
}

/// A row for each node, and those of the operands of the nodes that are
/// open. A statement is named by its offset and label, an operand by its
/// offset and role. Folded, a node shows its operands on its line.
fn node_rows(nodes: &[Node], depth: usize, open: &HashSet<String>, rows: &mut Vec<Row>) {
    for node in nodes {
        let id = node.offset.to_string();
        let is_open = open.contains(&id);
        // Its name: the offset, then its role or its label.
        let mut name = vec![Span::styled(format!("{:04X}", node.offset), DIM)];
        let what = match (&node.label, &node.role) {
            (_, Some(role)) => Some(Span::styled(role.clone(), ROLE)),
            (Some(label), None) => Some(Span::styled(format!("{}:", label), LABEL)),
            (None, None) => None,
        };
        if let Some(what) = what {
            name.extend([Span::raw("  "), what]);
        }
        // Its value: open, without its operands, which have rows of their
        // own.
        let shown = Node {
            children: if is_open {
                Vec::new()
            } else {
                node.children.clone()
            },
            ..node.clone()
        };
        let value: Vec<Span> = shown
            .parts()
            .into_iter()
            .map(|(part, text)| Span::styled(text, style(part)))
            .collect();
        let text = |spans: &[Span]| spans.iter().map(|s| s.content.as_ref()).collect::<String>();
        let mut row = Row::new(depth, text(&name), text(&value)).styled(name, value);
        if !node.children.is_empty() {
            row = row.folding(id.clone());
        }
        if node.role.is_none() {
            row = row.anchored(format!("{:04X}", node.offset));
        }
        row = match &node.target {
            Some(Target::Object(path)) => row.refers(Some(path.clone())),
            Some(Target::Code(offset)) => row.jumps(format!("{:04X}", offset)),
            None => row,
        };
        rows.push(row);
        if is_open {
            node_rows(&node.children, depth + 1, open, rows);
        }
    }
}

const DIM: Style = crate::ui::DIM;
/// An operand's role.
const ROLE: Style = Style::new()
    .fg(Color::DarkGray)
    .add_modifier(Modifier::ITALIC);
/// A statement's label.
const LABEL: Style = Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD);

/// The style of a part of a node's text.
fn style(part: Part) -> Style {
    match part {
        Part::Token(Kind::Control) => Style::new().fg(Color::Magenta),
        Part::Token(Kind::Call) => Style::new().fg(Color::Blue),
        Part::Token(Kind::Variable) => Style::new().fg(Color::Cyan),
        Part::Token(Kind::Constant) => Style::new().fg(Color::Green),
        Part::Token(Kind::Filler) | Part::Punctuation => DIM,
        Part::Label => Style::new().fg(Color::Yellow),
        Part::Function => Style::new().fg(Color::LightBlue),
        Part::Symbol => Style::new().add_modifier(Modifier::BOLD),
        Part::Token(Kind::Other) | Part::Plain => Style::new(),
    }
}
