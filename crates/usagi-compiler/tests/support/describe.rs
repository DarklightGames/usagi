#![allow(dead_code, unused_imports)]
//! A package's objects as text with their references written as paths, so
//! that two packages with the objects in another order can be compared.

use usagi_pkg::{Class, Enum, Function, ObjectRef, Package, State, Struct, TextBuffer};

/// Replaces `Export(n)`, `Import(n)` and `NameRef(n)` in the debug text of
/// a record with the paths and names they stand for.
pub fn resolve(package: &Package, debug: &str) -> String {
    let mut out = String::new();
    let mut rest = debug;
    while !rest.is_empty() {
        let hit = ["Export(", "Import(", "NameRef("]
            .iter()
            .filter_map(|p| rest.find(p).map(|i| (i, *p)))
            .min();
        let Some((i, prefix)) = hit else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..i]);
        let after = &rest[i + prefix.len()..];
        let end = after.find(')').unwrap();
        let number: i64 = after[..end].parse().unwrap_or(-1);
        let text = match prefix {
            "Export(" => package
                .full_path(ObjectRef::Export(number as usize))
                .unwrap_or_else(|| format!("?export {number}")),
            "Import(" => package
                .full_path(ObjectRef::Import(number as usize))
                .unwrap_or_else(|| format!("?import {number}")),
            _ => {
                if number >= 0 && (number as usize) < package.names().len() {
                    format!("'{}'", package.name(number as usize))
                } else {
                    format!("?name {number}")
                }
            }
        };
        out.push_str(&text);
        rest = &after[end + 1..];
    }
    out
}

/// The native data of export `index`, by its class, as text.
pub fn describe(package: &Package, index: usize) -> String {
    let export = &package.exports()[index];
    let class = package
        .full_path(export.class)
        .unwrap_or_else(|| "Core.Class".to_string());
    let at = package.native_start(index).unwrap_or(0);
    let name = class.rsplit('.').next().unwrap().to_lowercase();
    let debug = match name.as_str() {
        "class" => package.class(index).map(|(v, _)| {
            let defaults: Vec<String> = match package.properties(index) {
                Ok(list) => list
                    .map(|p| match p {
                        Ok(p) => match &p.value {
                            // The elements are indexes into the tables.
                            usagi_pkg::Value::Array { len, .. } => {
                                format!("{}[{}]=array {len}", p.name, p.array_index)
                            }
                            value => format!("{}[{}]={value:?}", p.name, p.array_index),
                        },
                        Err(e) => format!("unreadable {e}"),
                    })
                    .collect(),
                Err(e) => vec![format!("unreadable {e}")],
            };
            format!("{v:?} defaults {defaults:?}")
        }),
        "state" => package
            .read_native::<State>(index, at)
            .map(|(v, _)| format!("{v:?}")),
        "function" => package
            .read_native::<Function>(index, at)
            .map(|(v, _)| format!("{v:?}")),
        "struct" => package
            .read_native::<Struct>(index, at)
            .map(|(v, _)| format!("{v:?}")),
        "enum" => package
            .read_native::<Enum>(index, at)
            .map(|(v, _)| format!("{v:?}")),
        "const" => package
            .read_native::<usagi_pkg::Const>(index, at)
            .map(|(v, _)| format!("{v:?}")),
        "textbuffer" => package
            .read_native::<TextBuffer>(index, at)
            .map(|(v, _)| format!("{v:?}")),
        n if n.ends_with("property") => package.property_decl(index).map(|v| format!("{v:?}")),
        _ => Ok(String::new()),
    };
    let debug = debug.unwrap_or_else(|e| format!("unreadable: {e}"));
    resolve(package, &debug)
}

/// The names of a class's children in the order they're linked.
pub fn chain(package: &Package, class: &str) -> Vec<String> {
    let want = format!("{}.{}", package.name, class).to_lowercase();
    let Some(index) = (0..package.exports().len()).find(|i| {
        package
            .full_path(ObjectRef::Export(*i))
            .is_some_and(|p| p.to_lowercase() == want)
    }) else {
        return Vec::new();
    };
    let Ok((record, _)) = package.class(index) else {
        return Vec::new();
    };
    let mut at = record.state.structure.children;
    let mut names = Vec::new();
    while let ObjectRef::Export(i) = at {
        let e = &package.exports()[i];
        let kind = package
            .full_path(e.class)
            .unwrap_or_default()
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_string();
        names.push(format!("{}:{kind}", package.name(e.object_name)));
        let start = package.native_start(i).unwrap_or(0);
        at = match kind.as_str() {
            "Function" => package
                .read_native::<Function>(i, start)
                .map(|r| r.0.structure.field.next),
            "State" => package
                .read_native::<State>(i, start)
                .map(|r| r.0.structure.field.next),
            "Struct" => package
                .read_native::<Struct>(i, start)
                .map(|r| r.0.field.next),
            "Enum" => package
                .read_native::<Enum>(i, start)
                .map(|r| r.0.field.next),
            "Const" => package
                .read_native::<usagi_pkg::Const>(i, start)
                .map(|r| r.0.field.next),
            _ => package.property_decl(i).map(|r| r.field.next),
        }
        .unwrap_or(ObjectRef::Null);
    }
    names
}
