//! What the details pane shows, as plain data: an object's or a class's
//! properties (grouped as UnrealEd's property window groups them, or as
//! T3D), and a package's summary and tables.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use usagi_runtime::text::{self, Flags};
use usagi_runtime::usagi_pkg::{ObjectRef, Package, Property as Tag, Reading, Scope, StructRef};
use usagi_runtime::{ClassSource, Layout, Property, Type, Value, Values};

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

/// Where a row is: its property, and the steps down into its value (an
/// element of a static or dynamic array, or a member of a struct, by
/// index). The same row has the same path however the table is drawn, so
/// which rows are open is kept by path.
pub type Path = (usize, Vec<usize>);

/// A row of the table: a property, or an element or member inside one.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub path: Path,
    /// How deep inside its property it is: 0 for the property itself.
    pub depth: usize,
    /// Its name: a property's or a struct member's, or `[i]` for an element.
    pub name: String,
    /// Its value as text; for an array, how many elements it has.
    pub text: String,
    /// Where its value comes from; `None` inside a property, where it's the
    /// property's.
    pub layer: Option<Layer>,
    /// Its type: `None` for a static array, whose elements have the
    /// property's type.
    pub ty: Option<Type>,
    /// Its value; `None` for a static array.
    pub value: Option<Value>,
    /// Whether it has parts to show, and whether they're shown.
    pub parts: bool,
    pub open: bool,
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
    /// Its tags that no declaration reads, if it has any.
    pub stored: Option<Stored>,
}

/// Tags no declaration reads, with their values worked out from the tags
/// alone ([`usagi_runtime::tag_values`]).
#[derive(Debug, Clone)]
pub struct Stored {
    pub values: Values,
    /// Why each property's tags aren't read, by property.
    pub why: Vec<String>,
}

/// The heading the stored tags are under.
pub const STORED: &str = "(stored, not read)";

impl Properties {
    /// The table's lines: properties grouped by category, categories and
    /// properties in order of name, as UnrealEd sorts them; properties with
    /// no category last. Inside each property, the parts of the rows that
    /// are `open`, in order.
    pub fn lines(&self, filter: Filter, open: &HashSet<Path>) -> Vec<Line> {
        let layout = self.values.layout();
        let mut groups: BTreeMap<(bool, String), (String, Vec<Vec<Row>>)> = BTreeMap::new();
        for (i, property) in layout.properties().iter().enumerate() {
            let category = property.category.clone();
            let hidden = category
                .as_ref()
                .is_some_and(|c| self.hidden.iter().any(|h| h.eq_ignore_ascii_case(c)));
            let layer = |index: usize| {
                if self.own.contains(&(i, index)) {
                    Layer::Own
                } else {
                    self.base
                }
            };
            let own = (0..property.array_dim).any(|index| layer(index) == Layer::Own);
            let shown = match filter {
                Filter::Editable => property.is_editable() && !hidden,
                Filter::Set => own,
                Filter::All => true,
            };
            if !shown {
                continue;
            }
            let rows = property_rows(open, i, property, &self.values, i, &layer, self.base);
            let label = category.clone().unwrap_or_else(|| "(none)".to_string());
            let key = (category.is_none(), label.to_lowercase());
            groups
                .entry(key)
                .or_insert_with(|| (label, Vec::new()))
                .1
                .push(rows);
        }
        let mut lines = Vec::new();
        for (_, (label, mut properties)) in groups {
            properties.sort_by_key(|rows| rows[0].name.to_lowercase());
            lines.push(Line::Category(label));
            lines.extend(properties.into_iter().flatten().map(Line::Row));
        }
        // The tags nothing reads, whatever the filter: they're all its own.
        if let Some(stored) = &self.stored {
            lines.push(Line::Category(STORED.to_string()));
            let offset = layout.properties().len();
            for (j, property) in stored.values.layout().properties().iter().enumerate() {
                let rows = property_rows(
                    open,
                    offset + j,
                    property,
                    &stored.values,
                    j,
                    &|_| Layer::Own,
                    Layer::Own,
                );
                lines.extend(rows.into_iter().map(Line::Row));
            }
        }
        lines
    }

    /// The property a row's path starts with, and if it's a stored one,
    /// why its tags aren't read.
    pub fn property(&self, index: usize) -> (&Property, Option<&str>) {
        let declared = self.values.layout().properties();
        match declared.get(index) {
            Some(property) => (property, None),
            None => {
                let stored = self.stored.as_ref().expect("a row's property");
                let j = index - declared.len();
                (
                    &stored.values.layout().properties()[j],
                    Some(stored.why[j].as_str()),
                )
            }
        }
    }
}

/// The rows of a property: its value's, or a static array's own row and
/// its elements'. `path` is the rows' property index, `i` the property's
/// in `values`; `layer` says where each element's value comes from, and
/// `base` where the rest's do.
#[allow(clippy::too_many_arguments)]
fn property_rows(
    open: &HashSet<Path>,
    path: usize,
    property: &Property,
    values: &Values,
    i: usize,
    layer: &dyn Fn(usize) -> Layer,
    base: Layer,
) -> Vec<Row> {
    let value = |index: usize| values.get(i, index).expect("in the layout");
    let mut rows = Vec::new();
    if property.array_dim == 1 {
        push_value(
            &mut rows,
            open,
            (path, Vec::new()),
            0,
            property.text_name().to_string(),
            &property.ty,
            value(0),
            Some(layer(0)),
        );
    } else {
        // A static array: a row of its own, each element under it.
        let own = (0..property.array_dim).any(|index| layer(index) == Layer::Own);
        let row_path = (path, Vec::new());
        let is_open = open.contains(&row_path);
        rows.push(Row {
            path: row_path,
            depth: 0,
            name: property.text_name().to_string(),
            text: count(property.array_dim),
            layer: Some(if own { Layer::Own } else { base }),
            ty: None,
            value: None,
            parts: true,
            open: is_open,
        });
        if is_open {
            for index in 0..property.array_dim {
                push_value(
                    &mut rows,
                    open,
                    (path, vec![index]),
                    1,
                    format!("[{}]", index),
                    &property.ty,
                    value(index),
                    Some(layer(index)),
                );
            }
        }
    }
    rows
}

/// How many elements an array has, as its row says.
fn count(n: usize) -> String {
    match n {
        1 => "(1 element)".to_string(),
        n => format!("({} elements)", n),
    }
}

/// Adds the row for a value, and if it's open, the rows of its parts: a
/// dynamic array's elements, or a struct's members (a static array member
/// is a row whose elements are under it).
#[allow(clippy::too_many_arguments)]
fn push_value(
    rows: &mut Vec<Row>,
    open: &HashSet<Path>,
    path: Path,
    depth: usize,
    name: String,
    ty: &Type,
    value: &Value,
    layer: Option<Layer>,
) {
    let is_open = open.contains(&path);
    let (text, parts) = match (ty, value) {
        (Type::Array(_), Value::Array(elements)) => (count(elements.len()), !elements.is_empty()),
        (Type::Struct(layout), Value::Struct(_)) => (
            text::export_value(ty, value, None, Flags::default()),
            !layout.properties().is_empty(),
        ),
        _ => (text::export_value(ty, value, None, Flags::default()), false),
    };
    rows.push(Row {
        path: path.clone(),
        depth,
        name,
        text,
        layer,
        ty: Some(ty.clone()),
        value: Some(value.clone()),
        parts,
        open: parts && is_open,
    });
    if !(parts && is_open) {
        return;
    }
    let step = |k: usize| {
        let mut steps = path.1.clone();
        steps.push(k);
        (path.0, steps)
    };
    match (ty, value) {
        (Type::Array(inner), Value::Array(elements)) => {
            for (k, element) in elements.iter().enumerate() {
                push_value(
                    rows,
                    open,
                    step(k),
                    depth + 1,
                    format!("[{}]", k),
                    inner,
                    element,
                    None,
                );
            }
        }
        (Type::Struct(layout), Value::Struct(slots)) => {
            for (m, member) in layout.properties().iter().enumerate() {
                let slot = |index| &slots[layout.slot(m, index).expect("in the layout")];
                if member.array_dim == 1 {
                    push_value(
                        rows,
                        open,
                        step(m),
                        depth + 1,
                        member.text_name().to_string(),
                        &member.ty,
                        slot(0),
                        None,
                    );
                    continue;
                }
                let path = step(m);
                let member_open = open.contains(&path);
                rows.push(Row {
                    path: path.clone(),
                    depth: depth + 1,
                    name: member.text_name().to_string(),
                    text: count(member.array_dim),
                    layer: None,
                    ty: None,
                    value: None,
                    parts: true,
                    open: member_open,
                });
                if member_open {
                    for index in 0..member.array_dim {
                        let mut steps = path.1.clone();
                        steps.push(index);
                        push_value(
                            rows,
                            open,
                            (path.0, steps),
                            depth + 2,
                            format!("[{}]", index),
                            &member.ty,
                            slot(index),
                            None,
                        );
                    }
                }
            }
        }
        _ => unreachable!("only arrays and structs have parts"),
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
        stored: None,
    })
}

/// An object's properties: its class's defaults, with its own tags; and
/// the tags no declaration reads, as they're stored.
pub fn object_properties(data: &Data, object: &Scope) -> Result<Properties, String> {
    let package = &object.package;
    let export = &package.exports()[object.export];
    if export.class == ObjectRef::Null {
        return class_properties(data, object);
    }
    let title = package.reference(ObjectRef::Export(object.export));
    let class_name = class_path(package, object.export);
    let tags: Vec<Tag> = data
        .packages()
        .properties(package, object.export)
        .and_then(|tags| tags.collect::<Result<Vec<_>, _>>())
        .map_err(|e| format!("{}'s properties can't be read: {}", title, e))?;
    // Its class's defaults and the categories it hides, or why they can't
    // be known.
    let mut about = vec![format!("class {}", class_name)];
    let unknown_defaults = || {
        format!(
            "the defaults of its class, {}, can't be worked out",
            class_name
        )
    };
    let known = match data.packages().class_of(package, object.export) {
        Some(StructRef::Script(class)) => data
            .defaults
            .of(&class)
            .map(|defaults| {
                let hidden = data
                    .classes
                    .class_info(&class)
                    .map(|info| info.hidden_categories)
                    .unwrap_or_default();
                (defaults, hidden)
            })
            .ok_or_else(unknown_defaults),
        Some(StructRef::Native(native)) => {
            about[0].push_str(" (declared in C++)");
            data.classes
                .native_defaults(&data.defaults, package, &native)
                .map(|defaults| {
                    let hidden = native.hide_categories.iter().map(|c| c.to_string());
                    (defaults, hidden.collect())
                })
                .ok_or_else(unknown_defaults)
        }
        // `Core`'s intrinsic classes (`Package`, `IntProperty`, `Function`,
        // ...) are declared in C++ alone, with no properties.
        None if class_name.starts_with("Core.") => Err(format!(
            "its class, {}, is built into the engine: it has no properties",
            class_name
        )),
        None => Err(format!("its class, {}, can't be found", class_name)),
    };
    let flags = export.flags.names();
    if !flags.is_empty() {
        about.push(flags.join(" "));
    }
    let short_class = class_name.rsplit('.').next().unwrap_or_default();
    let (values, defaults, hidden, unread) = match known {
        Ok((defaults, hidden)) => {
            let mut values = Values::clone(&defaults);
            data.classes
                .apply(object, &mut values)
                .ok_or_else(|| format!("{}'s properties can't be read", title))?;
            let unread: Vec<(Tag, &str)> = tags
                .iter()
                .filter(|tag| tag.reading != Reading::Declared)
                .map(|tag| {
                    let why = match (tag.reading, values.layout().find(&tag.name)) {
                        (Reading::Skipped, Some(_)) => {
                            "the engine skips this tag: it doesn't fit the property's declaration"
                        }
                        (Reading::Skipped, None) => {
                            "the engine skips this tag: its class declares no such property"
                        }
                        _ => "this tag's declaration can't be read",
                    };
                    (tag.clone(), why)
                })
                .collect();
            (values, Some(defaults), hidden, unread)
        }
        Err(why) => {
            about.push(why);
            about.extend(declaration(data, object));
            let empty = Arc::new(Layout::new(short_class, Vec::new()));
            let unread = tags
                .iter()
                .map(|tag| (tag.clone(), "its class's declarations aren't known"))
                .collect();
            (Values::zero(empty), None, Vec::new(), unread)
        }
    };
    let own = tags
        .iter()
        .filter(|tag| tag.reading == Reading::Declared)
        .filter_map(|tag| Some((values.layout().find(&tag.name)?, tag.array_index as usize)))
        .collect();
    let stored = (!unread.is_empty()).then(|| {
        let tags: Vec<Tag> = unread.iter().map(|(tag, _)| tag.clone()).collect();
        let values = usagi_runtime::tag_values("", package, &tags);
        let why = values
            .layout()
            .properties()
            .iter()
            .map(|property| {
                let (_, why) = unread
                    .iter()
                    .find(|(tag, _)| tag.name.eq_ignore_ascii_case(&property.name))
                    .expect("a property for each tag");
                why.to_string()
            })
            .collect();
        Stored { values, why }
    });
    let name = package.name(export.object_name);
    let mut t3d = vec![format!("Begin Object Class={} Name={}", short_class, name)];
    t3d.extend(
        text::export_properties(&values, defaults.as_deref())
            .into_iter()
            .map(|line| format!("    {}", line)),
    );
    if let Some(stored) = &stored {
        t3d.extend(
            text::export_properties(&stored.values, None)
                .into_iter()
                .map(|line| format!("    // not read: {}", line)),
        );
    }
    t3d.push("End Object".to_string());
    Ok(Properties {
        title,
        about,
        values,
        own,
        base: Layer::Default,
        hidden,
        t3d,
        stored,
    })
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

/// What's known of an object whose properties can't be read: what
/// [`declaration`] knows, and its tags as far as they can be read.
pub fn fallback(data: &Data, object: &Scope) -> Vec<String> {
    let package = &object.package;
    let mut lines = declaration(data, object);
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

/// What's known of an object whose class's properties aren't, which is
/// often a declaration whose class is only in C++ (`IntProperty`,
/// `Function`, `State`, ...): a group's size, or a property's declaration.
pub fn declaration(data: &Data, object: &Scope) -> Vec<String> {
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
                    entry.name.to_string(),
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
            stored: None,
        }
    }

    /// Lines as `name=text layer`, each row indented by its depth, and
    /// `+`/`-` before a folded or open row.
    fn shown(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|line| match line {
                Line::Category(c) => format!("[{}]", c),
                Line::Row(r) => {
                    let marker = match (r.parts, r.open) {
                        (false, _) => "",
                        (true, false) => "+",
                        (true, true) => "-",
                    };
                    let layer = r
                        .layer
                        .map(|l| format!(" {}", l.label()))
                        .unwrap_or_default();
                    format!(
                        "{}{}{}={}{}",
                        "  ".repeat(r.depth),
                        marker,
                        r.name,
                        r.text,
                        layer
                    )
                }
            })
            .collect()
    }

    fn closed() -> HashSet<Path> {
        HashSet::new()
    }

    #[test]
    fn editable_properties_by_category_and_name() {
        let lines = sample().lines(Filter::Editable, &closed());
        assert_eq!(
            shown(&lines),
            [
                "[advanced]",
                "+Pair=(2 elements) default",
                "[Display]",
                "Alpha=0 default",
                "Zed=3 own",
            ]
        );
    }

    #[test]
    fn a_static_array_opens_to_its_elements() {
        let mut properties = sample();
        properties.own.insert((2, 1));
        let open: HashSet<Path> = [(2, Vec::new())].into();
        let lines = properties.lines(Filter::Editable, &open);
        assert_eq!(
            shown(&lines)[1..4],
            ["-Pair=(2 elements) own", "  [0]=0 default", "  [1]=0 own"]
        );
        assert_eq!(count(1), "(1 element)");
    }

    #[test]
    fn set_and_all() {
        let properties = sample();
        assert_eq!(
            shown(&properties.lines(Filter::Set, &closed())),
            ["[Display]", "Zed=3 own", "[(none)]", "Internal=9 own"]
        );
        let all = shown(&properties.lines(Filter::All, &closed()));
        assert!(all.contains(&"Secret=0 default".to_string()));
        assert_eq!(all.last().unwrap(), "Internal=9 own");
        assert_eq!(Filter::Editable.next().next().next(), Filter::Editable);
        assert_eq!(Filter::All.label(), "all");
    }

    #[test]
    fn stored_tags_come_last_whatever_the_filter() {
        let mut properties = sample();
        let layout = Arc::new(Layout::new("", vec![property("Odd", 2, false, None)]));
        let mut values = Values::zero(layout);
        values.set(0, 1, Value::Int(4));
        properties.stored = Some(Stored {
            values,
            why: vec!["because".into()],
        });
        for filter in [Filter::Editable, Filter::Set, Filter::All] {
            let lines = shown(&properties.lines(filter, &closed()));
            assert_eq!(
                lines[lines.len() - 2..],
                [format!("[{}]", STORED), "+Odd=(2 elements) own".into()]
            );
        }
        // Its elements, and which property a row is.
        let open: HashSet<Path> = [(5, Vec::new())].into();
        let lines = shown(&properties.lines(Filter::All, &open));
        assert_eq!(lines[lines.len() - 2..], ["  [0]=0 own", "  [1]=4 own"]);
        assert_eq!(properties.property(0).0.name, "Zed");
        assert_eq!(properties.property(0).1, None);
        let (odd, why) = properties.property(5);
        assert_eq!((odd.name.as_str(), why), ("Odd", Some("because")));
    }

    /// `Points`, an array of `Point { int X; int Pair[2]; }`, and `Where`,
    /// a lone `Point`, and `Empty`, an array with nothing in it.
    fn nested() -> Properties {
        let point = Arc::new(Layout::new(
            "Point",
            vec![
                Property::new("X", 1, 0, Type::Int),
                Property::new("Pair", 2, 0, Type::Int),
            ],
        ));
        let editable = |name: &str, ty: Type| Property::new(name, 1, CPF_EDIT, ty);
        let layout = Arc::new(Layout::new(
            "Thing",
            vec![
                editable(
                    "Points",
                    Type::Array(Box::new(Type::Struct(Arc::clone(&point)))),
                ),
                editable("Where", Type::Struct(Arc::clone(&point))),
                editable("Empty", Type::Array(Box::new(Type::Int))),
            ],
        ));
        let point_value = |x: i32, a: i32, b: i32| {
            Value::Struct(vec![Value::Int(x), Value::Int(a), Value::Int(b)])
        };
        let mut values = Values::zero(layout);
        values.set(
            0,
            0,
            Value::Array(vec![point_value(1, 2, 3), point_value(4, 5, 6)]),
        );
        values.set(1, 0, point_value(7, 8, 9));
        Properties {
            title: String::new(),
            about: Vec::new(),
            values,
            own: [(0, 0)].into(),
            base: Layer::Default,
            hidden: Vec::new(),
            t3d: Vec::new(),
            stored: None,
        }
    }

    #[test]
    fn arrays_of_structs_open_level_by_level() {
        let properties = nested();
        // Folded: an array's count, a struct's text; an empty array has
        // nothing to open.
        assert_eq!(
            shown(&properties.lines(Filter::Editable, &closed())),
            [
                "[(none)]",
                "Empty=(0 elements) default",
                "+Points=(2 elements) own",
                "+Where=(X=7,Pair[0]=8,Pair[1]=9) default",
            ]
        );
        // Open: the array, its first element, and that element's static
        // array member; and the lone struct.
        let open: HashSet<Path> = [(0, vec![]), (0, vec![0]), (0, vec![0, 1]), (1, vec![])].into();
        let lines = shown(&properties.lines(Filter::Editable, &open));
        assert_eq!(
            lines[2..],
            [
                "-Points=(2 elements) own",
                "  -[0]=(X=1,Pair[0]=2,Pair[1]=3)",
                "    X=1",
                "    -Pair=(2 elements)",
                "      [0]=2",
                "      [1]=3",
                "  +[1]=(X=4,Pair[0]=5,Pair[1]=6)",
                "-Where=(X=7,Pair[0]=8,Pair[1]=9) default",
                "  X=7",
                "  +Pair=(2 elements)",
            ]
        );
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
