//! `usagi pkg obj --code`: classes', states' and functions' bytecode,
//! disassembled.

use std::collections::{BTreeSet, HashMap};
use std::io::{self, Write};
use std::sync::Arc;

use serde_json::{Value as Json, json};
use usagi_pkg::disasm::{self, Kind, Listing, NativeFunction, Node, Options, Part, Target};
use usagi_pkg::{ObjectPattern, ObjectRef, Package, Packages};

use super::{BOLD, DIM, Style};
use crate::cli::{PkgObjArgs, PkgObjFormat};

/// Prints the code of the objects asked for. Returns whether all of it
/// could be read; problems are written to `err`.
pub fn code(
    args: &PkgObjArgs,
    packages: &Packages,
    package: &Arc<Package>,
    file: &str,
    color: bool,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<bool, String> {
    if !matches!(args.format, PkgObjFormat::Text | PkgObjFormat::Json) {
        return Err("--code only works with --format text or json".to_string());
    }
    if args.raw || !args.property.is_empty() {
        return Err("--code doesn't work with --raw or --property".to_string());
    }
    let exports = select(package, args, file)?;
    let natives = packages.natives(package);
    let options = Options {
        positions: args.positions,
    };
    let mut ok = true;
    let mut objects = Vec::new();
    for export in exports {
        let reference = package.reference(ObjectRef::Export(export));
        match read(package, export, &natives, options) {
            Ok(code) => objects.push((reference, code)),
            Err(e) => {
                writeln!(err, "usagi: {}: {}: {}", file, reference, e)
                    .map_err(|e| e.to_string())?;
                ok = false;
            }
        }
    }
    let style = Style { color };
    match args.format {
        PkgObjFormat::Json => json_out(&objects, options, out),
        _ => text(&objects, options, style, out),
    }
    .map_err(|e| e.to_string())?;
    Ok(ok)
}

/// An object's code, and where its source is.
struct Code {
    line: i32,
    text_pos: i32,
    listing: Listing,
}

fn read(
    package: &Package,
    export: usize,
    natives: &HashMap<u16, Vec<NativeFunction>>,
    options: Options,
) -> usagi_pkg::Result<Code> {
    let structure = package
        .structure(export)?
        .expect("a class, state or function");
    let listing = disasm::disassemble(package, Some(export), &structure.script, natives, options)?;
    Ok(Code {
        line: structure.line,
        text_pos: structure.text_pos,
        listing,
    })
}

/// Whether an export has code: a class, state or function.
pub(super) fn has_code(package: &Package, export: usize) -> bool {
    let class = package.exports()[export].class;
    class == ObjectRef::Null
        || package.full_path(class).is_some_and(|path| {
            path.eq_ignore_ascii_case("Core.State") || path.eq_ignore_ascii_case("Core.Function")
        })
}

/// The exports whose code is shown, in table order: those asked for that
/// have code, and the states and functions in them (every one with code if
/// none is asked for), of the classes asked for.
fn select(package: &Package, args: &PkgObjArgs, file: &str) -> Result<Vec<usize>, String> {
    let count = package.exports().len();
    let mut wanted = BTreeSet::new();
    if args.objects.is_empty() {
        wanted.extend(0..count);
    }
    for text in &args.objects {
        let pattern: ObjectPattern = text.parse()?;
        let found = package.find_exports(&pattern);
        if found.is_empty() {
            return Err(super::obj::not_found(package, &pattern, file));
        }
        if !pattern.is_glob() && !found.iter().any(|&i| has_code(package, i)) {
            return Err(format!(
                "{} has no code: only classes, states and functions have",
                package.reference(ObjectRef::Export(found[0]))
            ));
        }
        wanted.extend(found);
    }
    let of_class = |i: usize| {
        args.class.is_empty()
            || args
                .class
                .iter()
                .any(|class| super::obj::is_class(package, i, class))
    };
    Ok((0..count)
        .filter(|&i| has_code(package, i) && of_class(i) && within(package, i, &wanted))
        .collect())
}

/// Whether an export is one of `wanted`, or inside one.
fn within(package: &Package, export: usize, wanted: &BTreeSet<usize>) -> bool {
    let mut at = ObjectRef::Export(export);
    for _ in 0..64 {
        match at {
            ObjectRef::Export(i) if wanted.contains(&i) => return true,
            ObjectRef::Export(i) => at = package.exports()[i].outer,
            _ => return false,
        }
    }
    false
}

/// The listing's lines, with offsets and labels lined up.
fn text(
    objects: &[(String, Code)],
    options: Options,
    style: Style,
    out: &mut impl Write,
) -> io::Result<()> {
    for (i, (reference, code)) in objects.iter().enumerate() {
        if i > 0 {
            writeln!(out)?;
        }
        let mut header = format!("// {}", reference);
        if options.positions {
            header.push_str(&format!(
                " (line {}, text pos {})",
                code.line, code.text_pos
            ));
        }
        writeln!(out, "{}", style.paint(BOLD, &header))?;
        let width = code
            .listing
            .statements
            .iter()
            .filter_map(|node| node.label.as_ref().map(|label| label.len() + 2))
            .max()
            .unwrap_or(0);
        for node in &code.listing.statements {
            let label = node
                .label
                .as_ref()
                .map(|label| format!("{}:", label))
                .unwrap_or_default();
            let padding = " ".repeat(width - node.label.as_ref().map_or(0, |_| label.len()));
            writeln!(
                out,
                "{}  {}{}{}",
                style.paint(DIM, &format!("{:04X}", node.offset)),
                style.paint(LABEL, &label),
                padding,
                coloured(node, style),
            )?;
        }
    }
    Ok(())
}

/// A statement's label, bold yellow.
const LABEL: &str = "1;33";

/// A node's text, coloured by what each part of it is, a run of parts of
/// one colour at a time.
fn coloured(node: &Node, style: Style) -> String {
    let mut runs: Vec<(Option<&str>, String)> = Vec::new();
    for (part, text) in node.parts() {
        let colour = colour(part).filter(|_| !text.trim().is_empty());
        match runs.last_mut() {
            Some((last, run)) if *last == colour => run.push_str(&text),
            _ => runs.push((colour, text)),
        }
    }
    runs.into_iter()
        .map(|(colour, text)| match colour {
            Some(code) => style.paint(code, &text),
            None => text,
        })
        .collect()
}

/// The colour of a part of a node's text (SGR), if it has one.
fn colour(part: Part) -> Option<&'static str> {
    match part {
        Part::Token(Kind::Control) => Some("35"),
        Part::Token(Kind::Call) => Some("34"),
        Part::Token(Kind::Variable) => Some(super::CYAN),
        Part::Token(Kind::Constant) => Some(super::GREEN),
        Part::Token(Kind::Filler) | Part::Punctuation => Some(DIM),
        Part::Label => Some(super::YELLOW),
        Part::Function => Some("94"),
        Part::Symbol => Some(BOLD),
        Part::Token(Kind::Other) | Part::Plain => None,
    }
}

fn json_out(objects: &[(String, Code)], options: Options, out: &mut impl Write) -> io::Result<()> {
    let objects: Vec<Json> = objects
        .iter()
        .map(|(reference, code)| {
            let mut object = json!({
                "reference": reference,
                "code": code.listing.statements.iter().map(node_json).collect::<Vec<_>>(),
            });
            if options.positions {
                object["line"] = json!(code.line);
                object["text_pos"] = json!(code.text_pos);
            }
            object
        })
        .collect();
    serde_json::to_writer_pretty(&mut *out, &objects)?;
    writeln!(out)
}

/// A node as JSON: the tree, with each token's operands.
pub(crate) fn node_json(node: &Node) -> Json {
    let mut json = json!({ "offset": node.offset, "op": node.op });
    if let Some(note) = &node.note {
        json["note"] = json!(note);
    }
    if let Some(label) = &node.label {
        json["label"] = json!(label);
    }
    if let Some(role) = &node.role {
        json["role"] = json!(role);
    }
    match &node.target {
        Some(Target::Object(path)) => json["object"] = json!(path),
        Some(Target::Code(offset)) => json["jump"] = json!(offset),
        None => {}
    }
    if !node.children.is_empty() {
        json["children"] = node.children.iter().map(node_json).collect();
    }
    json
}
