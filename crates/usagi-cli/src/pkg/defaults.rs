//! `usagi pkg defaults`: print classes' default properties, worked out
//! through their superclasses (`usagi_runtime::Defaults`, with the game's
//! packages as the source).

use std::collections::BTreeSet;
use std::io::{self, Write};
use std::sync::Arc;

use serde_json::{Value as Json, json};
use usagi_pkg::{ObjectPattern, ObjectRef, Package, Packages, Scope};
use usagi_runtime::{ClassSource, CompiledClasses, Defaults, MAX_CHAIN, Values, text};

use super::{DIM, Style};
use crate::cli::{PkgDefaultsArgs, PkgDefaultsFormat};

/// `usagi pkg defaults`: prints the defaults of the classes asked for.
/// Returns whether every class's defaults could be worked out; problems are
/// written to `err`.
pub fn defaults(
    args: &PkgDefaultsArgs,
    color: bool,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<bool, String> {
    let file = args.path.display().to_string();
    let packages = Packages::new(super::game::search_paths(&args.path));
    let package = packages.add(Package::read(&args.path).map_err(|e| format!("{}: {}", file, e))?);
    let classes = select(&package, &args.classes, &file)?;
    let compiled = CompiledClasses::new(Arc::new(packages));
    let defaults = Defaults::new(&compiled);
    let shown: Vec<Shown> = classes
        .into_iter()
        .map(|export| Shown::new(&defaults, &package, export, args.all))
        .collect();
    let style = Style { color };
    match args.format {
        PkgDefaultsFormat::Text => write_text(&shown, style, out),
        PkgDefaultsFormat::Json => write_json(&shown, out),
    }
    .map_err(|e| e.to_string())?;
    let mut ok = true;
    for class in &shown {
        if let Err(reason) = &class.lines {
            writeln!(
                err,
                "usagi: {}: {}: its defaults can't be worked out: {}",
                file, class.reference, reason
            )
            .map_err(|e| e.to_string())?;
            ok = false;
        }
    }
    Ok(ok)
}

/// The classes to show, in table order: those matching the patterns, or
/// every class. An export with no data isn't a class, but a deleted one.
fn select(package: &Package, patterns: &[String], file: &str) -> Result<Vec<usize>, String> {
    let is_class = |export: usize| {
        package.exports()[export].class == ObjectRef::Null
            && !package.export_data(export).is_empty()
    };
    if patterns.is_empty() {
        return Ok((0..package.exports().len())
            .filter(|&e| is_class(e))
            .collect());
    }
    let mut classes = BTreeSet::new();
    for text in patterns {
        let pattern: ObjectPattern = text.parse()?;
        let found: Vec<usize> = package.find_exports(&pattern);
        if found.is_empty() {
            return Err(super::obj::not_found(package, &pattern, file));
        }
        let found_classes: Vec<usize> = found.iter().copied().filter(|&e| is_class(e)).collect();
        if found_classes.is_empty() {
            return Err(format!(
                "{} isn't a class: it's {}",
                pattern,
                package.reference(ObjectRef::Export(found[0]))
            ));
        }
        classes.extend(found_classes);
    }
    Ok(classes.into_iter().collect())
}

/// A class's defaults, as text lines (`Name=Value`), or why they can't be
/// worked out.
struct Shown {
    reference: String,
    superclass: Option<String>,
    lines: Result<Vec<String>, String>,
}

impl Shown {
    fn new(
        defaults: &Defaults<&CompiledClasses>,
        package: &Arc<Package>,
        export: usize,
        all: bool,
    ) -> Shown {
        let classes = *defaults.source();
        let scope = Scope {
            package: Arc::clone(package),
            export,
        };
        // As the package names it, whether or not it can be found.
        let superclass = super_ref(&scope)
            .filter(|&parent| parent != ObjectRef::Null)
            .map(|parent| package.reference(parent));
        let lines = match defaults.with_parent(&scope) {
            Some((values, parent)) => Ok(lines(&values, parent.as_deref(), all)),
            None => Err(why_unknown(classes, &scope)),
        };
        Shown {
            reference: package.reference(ObjectRef::Export(export)),
            superclass,
            lines,
        }
    }
}

fn lines(values: &Values, parent: Option<&Values>, all: bool) -> Vec<String> {
    text::export_properties(values, if all { None } else { parent })
}

/// A class's superclass, as its package refers to it; `None` if the class
/// can't be read.
fn super_ref(scope: &Scope) -> Option<ObjectRef> {
    let structure = scope.package.structure(scope.export).ok().flatten()?;
    Some(structure.field.super_field)
}

/// Why a class's defaults can't be worked out: the first class up its
/// chain that can't be read, or a loop.
fn why_unknown(classes: &CompiledClasses, scope: &Scope) -> String {
    let packages = classes.packages();
    let mut current = scope.clone();
    for _ in 0..MAX_CHAIN {
        let package = &current.package;
        let name = package.reference(ObjectRef::Export(current.export));
        let Some(parent_ref) = super_ref(&current) else {
            return format!("{} can't be read", name);
        };
        let parent = match parent_ref {
            ObjectRef::Null => None,
            parent_ref => match packages.resolve(package, parent_ref) {
                Some(parent) => Some(parent),
                None => {
                    return format!(
                        "the superclass of {}, {}, can't be found",
                        name,
                        package.reference(parent_ref)
                    );
                }
            },
        };
        let Some(layout) = classes.layout(&current) else {
            return format!("the declarations of {}'s properties can't be read", name);
        };
        if classes.apply(&current, &mut Values::zero(layout)).is_none() {
            return format!("{}'s default properties can't be read", name);
        }
        match parent {
            Some(parent) => current = parent,
            None => break,
        }
    }
    "its superclasses extend each other in a loop".to_string()
}

fn write_text(classes: &[Shown], style: Style, out: &mut impl Write) -> io::Result<()> {
    for (i, class) in classes.iter().enumerate() {
        if i > 0 {
            writeln!(out)?;
        }
        let comment = match &class.superclass {
            Some(superclass) => format!("// {} extends {}", class.reference, superclass),
            None => format!("// {}", class.reference),
        };
        writeln!(out, "{}", style.paint(DIM, &comment))?;
        match &class.lines {
            Ok(lines) => {
                writeln!(out, "defaultproperties\n{{")?;
                for line in lines {
                    writeln!(out, "    {}", line)?;
                }
                writeln!(out, "}}")?;
            }
            Err(reason) => {
                let text = format!("// its defaults can't be worked out: {}", reason);
                writeln!(out, "{}", style.paint(DIM, &text))?;
            }
        }
    }
    Ok(())
}

fn write_json(classes: &[Shown], out: &mut impl Write) -> io::Result<()> {
    let classes: Vec<Json> = classes
        .iter()
        .map(|class| {
            let mut object = json!({
                "class": class.reference,
                "superclass": class.superclass,
            });
            match &class.lines {
                Ok(lines) => {
                    let properties: Vec<Json> = lines
                        .iter()
                        .map(|line| {
                            let (name, value) = line.split_once('=').expect("Name=Value");
                            json!({ "name": name, "value": value })
                        })
                        .collect();
                    object["properties"] = Json::Array(properties);
                }
                Err(reason) => object["error"] = Json::String(reason.clone()),
            }
            object
        })
        .collect();
    serde_json::to_writer_pretty(&mut *out, &classes)?;
    writeln!(out)
}
