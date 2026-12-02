//! What the details pane shows, as plain data: an object's or a class's
//! properties (grouped as UnrealEd's property window groups them, or as
//! T3D), and a package's summary and tables.

use std::collections::{BTreeMap, HashSet};

use usagi_runtime::text::{self, Flags};
use usagi_runtime::usagi_pkg::{ObjectRef, Package, Scope};
use usagi_runtime::{ClassSource, Value, Values};

use crate::data::{Data, class_path};

/// Where an element's value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    /// The object's or class's own: one of its tags.
    Own,
    /// An object's class's default.
    Default,
    /// A class's superclass's.
    Inherited,
}

impl Layer {
    pub fn label(self) -> &'static str {
        match self {
            Layer::Own => "own",
            Layer::Default => "default",
            Layer::Inherited => "inherited",
        }
    }
}

/// Which properties the table shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    /// Those UnrealEd's property window shows: editable ones, apart from
    /// the class's hidden categories.
    #[default]
    Editable,
    /// Those the object or class sets itself.
    Set,
    /// Every one.
    All,
}

impl Filter {
    pub fn next(self) -> Filter {
        match self {
            Filter::Editable => Filter::Set,
            Filter::Set => Filter::All,
            Filter::All => Filter::Editable,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Filter::Editable => "editable",
            Filter::Set => "set",
            Filter::All => "all",
        }
    }
}

/// An element of a property, as a row of the table.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub property: usize,
    pub index: usize,
    /// Its name, with its index for an element of a static array.
    pub name: String,
    pub text: String,
    pub layer: Layer,
    pub value: Value,
}

/// A line of the table: a category's heading, or a row.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Category(String),
    Row(Row),
}

/// An object's or a class's properties.
#[derive(Debug, Clone)]
pub struct Properties {
    /// `Class'Engine.Light'`, `Light'RO-Arad.myLevel.Light12'`.
    pub title: String,
    /// What else is worth knowing about it, a line each.
    pub about: Vec<String>,
    pub values: Values,
    /// The elements it sets itself.
    pub own: HashSet<(usize, usize)>,
    /// Where the rest come from.
    pub base: Layer,
    /// Categories its class hides.
    pub hidden: Vec<String>,
    /// As T3D: an object's `Begin Object` block, a class's
    /// `defaultproperties`.
    pub t3d: Vec<String>,
}

impl Properties {
    /// The table's lines: rows grouped by category, categories and rows
    /// in order of name, as UnrealEd sorts them; properties with no
    /// category last.
    pub fn lines(&self, filter: Filter) -> Vec<Line> {
        let layout = self.values.layout();
        let mut groups: BTreeMap<(bool, String), (String, Vec<Row>)> = BTreeMap::new();
        for (i, property) in layout.properties().iter().enumerate() {
            let category = property.category.clone();
            let hidden = category
                .as_ref()
                .is_some_and(|c| self.hidden.iter().any(|h| h.eq_ignore_ascii_case(c)));
            for index in 0..property.array_dim {
                let layer = if self.own.contains(&(i, index)) {
                    Layer::Own
                } else {
                    self.base
                };
                let shown = match filter {
                    Filter::Editable => property.is_editable() && !hidden,
                    Filter::Set => layer == Layer::Own,
                    Filter::All => true,
                };
                if !shown {
                    continue;
                }
                let value = self.values.get(i, index).expect("in the layout").clone();
                let name = if property.array_dim > 1 {
                    format!("{}[{}]", property.text_name(), index)
                } else {
                    property.text_name().to_string()
                };
                let label = category.clone().unwrap_or_else(|| "(none)".to_string());
                let key = (category.is_none(), label.to_lowercase());
                groups
                    .entry(key)
                    .or_insert_with(|| (label, Vec::new()))
                    .1
                    .push(Row {
                        property: i,
                        index,
                        name,
                        text: text::export_value(&property.ty, &value, None, Flags::default()),
                        layer,
                        value,
                    });
            }
        }
        let mut lines = Vec::new();
        for (_, (label, mut rows)) in groups {
            rows.sort_by(|a, b| {
                (a.name.to_lowercase(), a.index).cmp(&(b.name.to_lowercase(), b.index))
            });
            lines.push(Line::Category(label));
            lines.extend(rows.into_iter().map(Line::Row));
        }
        lines
    }
}

/// A class's properties: its defaults, against its superclass's.
pub fn class_properties(data: &Data, class: &Scope) -> Result<Properties, String> {
    let package = &class.package;
    let title = package.reference(ObjectRef::Export(class.export));
    let info = data
        .classes
        .class_info(class)
        .map_err(|e| format!("{} can't be read: {}", title, e))?;
    let (values, parent) = data
        .defaults
        .with_parent(class)
        .ok_or_else(|| format!("{}'s defaults can't be worked out", title))?;
    let own = values
        .changes(parent.as_deref())
        .into_iter()
        .map(|change| (change.property, change.index))
        .collect();
    let mut about = Vec::new();
    if let Some(superclass) = &info.superclass {
        about.push(format!("extends {}", superclass));
    }
    let mut flags = Vec::new();
    for (set, word) in [
        (info.is_abstract(), "abstract"),
        (info.is_placeable(), "placeable"),
        (info.native, "native"),
        (info.is_per_object_config(), "perobjectconfig"),
    ] {
        if set {
            flags.push(word.to_string());
        }
    }
    if info.is_config() {
        let name = info.config_name.as_deref().unwrap_or("System");
        flags.push(format!("config({})", name));
    }
    if let Some(within) = info.within.as_ref().filter(|w| *w != "Core.Object") {
        flags.push(format!("within {}", within));
    }
    if !flags.is_empty() {
        about.push(flags.join(" "));
    }
    if !info.hidden_categories.is_empty() {
        about.push(format!(
            "hidecategories({})",
            info.hidden_categories.join(",")
        ));
    }
    let mut t3d = vec!["defaultproperties".to_string(), "{".to_string()];
    t3d.extend(
        text::export_properties(&values, parent.as_deref())
            .into_iter()
            .map(|line| format!("    {}", line)),
    );
    t3d.push("}".to_string());
    Ok(Properties {
        title,
        about,
        values: (*values).clone(),
        own,
        base: Layer::Inherited,
        hidden: info.hidden_categories,
        t3d,
    })
}

/// An object's properties: its class's defaults, with its own tags.
pub fn object_properties(data: &Data, object: &Scope) -> Result<Properties, String> {
    let package = &object.package;
    let export = &package.exports()[object.export];
    if export.class == ObjectRef::Null {
        return class_properties(data, object);
    }
    let title = package.reference(ObjectRef::Export(object.export));
    let class_name = class_path(package, object.export);
    let class = data
        .packages()
        .resolve(package, export.class)
        .ok_or_else(|| {
            // `Core`'s intrinsic classes (`Package`, `IntProperty`, `Function`,
            // ...) are declared in C++ alone.
            if class_name.starts_with("Core.") {
                format!(
                    "its class, {}, is built into the engine: it has no properties",
                    class_name
                )
            } else {
                format!("its class, {}, can't be found", class_name)
            }
        })?;
    let defaults = data.defaults.of(&class).ok_or_else(|| {
        format!(
            "the defaults of its class, {}, can't be worked out",
            class_name
        )
    })?;
    let mut values = Values::clone(&defaults);
    data.classes
        .apply(object, &mut values)
        .ok_or_else(|| format!("{}'s properties can't be read", title))?;
    let own = own_tags(package, object.export, &values);
    let hidden = data
        .classes
        .class_info(&class)
        .map(|info| info.hidden_categories)
        .unwrap_or_default();
    let mut about = vec![format!("class {}", class_name)];
    let flags = export.flags.names();
    if !flags.is_empty() {
        about.push(flags.join(" "));
    }
    let name = package.name(export.object_name);
    let short_class = class_name.rsplit('.').next().unwrap_or_default();
    let mut t3d = vec![format!("Begin Object Class={} Name={}", short_class, name)];
    t3d.extend(
        text::export_properties(&values, Some(&defaults))
            .into_iter()
            .map(|line| format!("    {}", line)),
    );
    t3d.push("End Object".to_string());
    Ok(Properties {
        title,
        about,
        values,
        own,
        base: Layer::Default,
        hidden,
        t3d,
    })
}

/// The elements an export's tags set.
fn own_tags(package: &Package, export: usize, values: &Values) -> HashSet<(usize, usize)> {
    let Ok(properties) = package.properties(export) else {
        return HashSet::new();
    };
    properties
        .flatten()
        .filter_map(|tag| {
            let property = values.layout().find(&tag.name)?;
            Some((property, tag.array_index as usize))
        })
        .collect()
}

/// `CPF_` flags' names (`EPropertyFlags`, `Core/Inc/UnObjBas.h`).
/// `0x01000000` is both `CPF_Button` and `CPF_Cache`.
const PROPERTY_FLAGS: &[(u32, &str)] = &[
    (0x0000_0001, "Edit"),
    (0x0000_0002, "Const"),
    (0x0000_0004, "Input"),
    (0x0000_0008, "ExportObject"),
    (0x0000_0010, "OptionalParm"),
    (0x0000_0020, "Net"),
    (0x0000_0040, "EditConstArray"),
    (0x0000_0080, "Parm"),
    (0x0000_0100, "OutParm"),
    (0x0000_0200, "SkipParm"),
    (0x0000_0400, "ReturnParm"),
    (0x0000_0800, "CoerceParm"),
    (0x0000_1000, "Native"),
    (0x0000_2000, "Transient"),
    (0x0000_4000, "Config"),
    (0x0000_8000, "Localized"),
    (0x0001_0000, "Travel"),
    (0x0002_0000, "EditConst"),
    (0x0004_0000, "GlobalConfig"),
    (0x0010_0000, "OnDemand"),
    (0x0020_0000, "New"),
    (0x0040_0000, "NeedCtorLink"),
    (0x0080_0000, "NoExport"),
    (0x0100_0000, "Cache"),
    (0x0200_0000, "CommentString"),
    (0x0400_0000, "EditInline"),
    (0x0800_0000, "EdFindable"),
    (0x1000_0000, "EditInlineUse"),
    (0x2000_0000, "Deprecated"),
    (0x4000_0000, "EditInlineNotify"),
    (0x8000_0000, "Automated"),
];

/// Property flags as their names.
pub fn property_flags(flags: u32) -> String {
    let names: Vec<&str> = PROPERTY_FLAGS
        .iter()
        .filter(|(bit, _)| flags & bit != 0)
        .map(|(_, name)| *name)
        .collect();
    flags_text(&names, 0)
}

/// What's known of an object whose properties can't be worked out, which
/// is often a declaration whose class is only in C++ (`IntProperty`,
/// `Function`, `State`, ...): a property's declaration, and the object's
/// tags as they're stored.
pub fn fallback(data: &Data, object: &Scope) -> Vec<String> {
    let package = &object.package;
    let export = &package.exports()[object.export];
    let mut lines = Vec::new();
    if class_path(package, object.export).eq_ignore_ascii_case("Core.Package") {
        let inside = package
            .exports()
            .iter()
            .filter(|e| e.outer == ObjectRef::Export(object.export))
            .count();
        lines.push(format!(
            "a group, with {} object{} directly inside it",
            inside,
            if inside == 1 { "" } else { "s" }
        ));
    }
    if let ObjectRef::Export(outer) = export.outer {
        let outer = Scope {
            package: std::sync::Arc::clone(package),
            export: outer,
        };
        let name = package.name(export.object_name);
        let declared = data.classes.layout(&outer).and_then(|layout| {
            let i = layout.find(name)?;
            Some(layout.properties()[i].clone())
        });
        if let Some(property) = declared {
            lines.push(format!(
                "type      {}",
                crate::details::type_name(&property.ty)
            ));
            if property.array_dim > 1 {
                lines.push(format!("elements  {}", property.array_dim));
            }
            lines.push(format!("flags     {}", property_flags(property.flags)));
            if let Some(category) = &property.category {
                lines.push(format!("category  {}", category));
            }
            if let Some(comment) = &property.comment {
                lines.push(format!("comment   {}", comment));
            }
        }
    }
    if let Ok(tags) = package.properties(object.export) {
        let tags: Vec<String> = tags
            .flatten()
            .map(|tag| format!("    {}={}", tag.t3d_name(), package.t3d_value(&tag.value)))
            .collect();
        if !tags.is_empty() {
            lines.push("tags, as stored:".to_string());
            lines.extend(tags);
        }
    }
    lines
}

/// A package's summary, as lines of a label and a value.
pub fn summary(package: &Package, file: &str) -> Vec<(String, String)> {
    let s = &package.summary;
    let mut lines = vec![
        ("file".to_string(), file.to_string()),
        (
            "version".to_string(),
            format!("{} (licensee {})", s.version(), s.licensee_version()),
        ),
        (
            "flags".to_string(),
            flags_text(&s.package_flags.names(), s.package_flags.unknown()),
        ),
        (
            "guid".to_string(),
            format!(
                "{:08X}{:08X}{:08X}{:08X}",
                s.guid.a, s.guid.b, s.guid.c, s.guid.d
            ),
        ),
        ("names".to_string(), package.names().len().to_string()),
        ("imports".to_string(), package.imports().len().to_string()),
        ("exports".to_string(), package.exports().len().to_string()),
    ];
    for (i, generation) in s.generations.iter().enumerate() {
        lines.push((
            if i == 0 { "generations" } else { "" }.to_string(),
            format!(
                "{}: {} exports, {} names",
                i + 1,
                generation.export_count,
                generation.name_count
            ),
        ));
    }
    lines
}

fn flags_text(names: &[&str], unknown: u32) -> String {
    let mut words: Vec<String> = names.iter().map(|n| n.to_string()).collect();
    if unknown != 0 {
        words.push(format!("0x{:08X}", unknown));
    }
    if words.is_empty() {
        "none".to_string()
    } else {
        words.join(" ")
    }
}

/// A table: its column headings and rows of cells.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table {
    pub headings: Vec<&'static str>,
    pub rows: Vec<Vec<String>>,
}

pub fn names(package: &Package) -> Table {
    Table {
        headings: vec!["#", "name", "flags"],
        rows: package
            .names()
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                vec![
                    i.to_string(),
                    entry.name.clone(),
                    format!("0x{:08X}", entry.flags),
                ]
            })
            .collect(),
    }
}

pub fn imports(package: &Package) -> Table {
    Table {
        headings: vec!["#", "class", "object"],
        rows: (0..package.imports().len())
            .map(|i| {
                let object = ObjectRef::Import(i);
                vec![
                    format!("-{}", i + 1),
                    package
                        .object_class_name(object)
                        .unwrap_or_default()
                        .to_string(),
                    package.full_path(object).unwrap_or_default(),
                ]
            })
            .collect(),
    }
}

pub fn exports(package: &Package) -> Table {
    Table {
        headings: vec!["#", "class", "object", "size", "flags"],
        rows: package
            .exports()
            .iter()
            .enumerate()
            .map(|(i, export)| {
                let object = ObjectRef::Export(i);
                vec![
                    (i + 1).to_string(),
                    package.class_name(export).to_string(),
                    package.full_path(object).unwrap_or_default(),
                    export.serial_size.to_string(),
                    flags_text(&export.flags.names(), export.flags.unknown()),
                ]
            })
            .collect(),
    }
}

/// The object an element's value refers to, if it's one.
pub fn reference(value: &Value) -> Option<&str> {
    match value {
        Value::Object(Some(path)) => Some(&path.path),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use usagi_runtime::{CPF_EDIT, Layout, ObjectPath, Property, Type};

    fn property(name: &str, dim: usize, editable: bool, category: Option<&str>) -> Property {
        let mut p = Property::new(name, dim, if editable { CPF_EDIT } else { 0 }, Type::Int);
        p.category = category.map(str::to_string);
        p
    }

    fn sample() -> Properties {
        let layout = Arc::new(Layout::new(
            "Thing",
            vec![
                property("Zed", 1, true, Some("Display")),
                property("Alpha", 1, true, Some("Display")),
                property("Pair", 2, true, Some("advanced")),
                property("Secret", 1, true, Some("Hidden")),
                property("Internal", 1, false, None),
            ],
        ));
        let mut values = Values::zero(layout);
        values.set(0, 0, Value::Int(3));
        values.set(4, 0, Value::Int(9));
        Properties {
            title: "Thing'Pkg.Thing'".into(),
            about: Vec::new(),
            values,
            own: [(0, 0), (4, 0)].into(),
            base: Layer::Default,
            hidden: vec!["hidden".into()],
            t3d: Vec::new(),
        }
    }

    fn shown(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|line| match line {
                Line::Category(c) => format!("[{}]", c),
                Line::Row(r) => format!("{}={} {}", r.name, r.text, r.layer.label()),
            })
            .collect()
    }

    #[test]
    fn editable_properties_by_category_and_name() {
        let lines = sample().lines(Filter::Editable);
        assert_eq!(
            shown(&lines),
            [
                "[advanced]",
                "Pair[0]=0 default",
                "Pair[1]=0 default",
                "[Display]",
                "Alpha=0 default",
                "Zed=3 own",
            ]
        );
    }

    #[test]
    fn set_and_all() {
        let properties = sample();
        assert_eq!(
            shown(&properties.lines(Filter::Set)),
            ["[Display]", "Zed=3 own", "[(none)]", "Internal=9 own"]
        );
        let all = shown(&properties.lines(Filter::All));
        assert!(all.contains(&"Secret=0 default".to_string()));
        assert_eq!(all.last().unwrap(), "Internal=9 own");
        assert_eq!(Filter::Editable.next().next().next(), Filter::Editable);
        assert_eq!(Filter::All.label(), "all");
    }

    #[test]
    fn references() {
        let path = ObjectPath::new("Texture", "Pkg.Wall");
        assert_eq!(reference(&Value::Object(Some(path))), Some("Pkg.Wall"));
        assert_eq!(reference(&Value::Object(None)), None);
        assert_eq!(reference(&Value::Int(1)), None);
    }

    #[test]
    fn property_flag_names() {
        assert_eq!(property_flags(0), "none");
        assert_eq!(property_flags(0x0002_0001), "Edit EditConst");
    }

    #[test]
    fn flags() {
        assert_eq!(flags_text(&[], 0), "none");
        assert_eq!(flags_text(&["Public"], 0x10), "Public 0x00000010");
    }
}
