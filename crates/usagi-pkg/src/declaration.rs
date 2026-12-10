//! What a class, or an object of a class's script, declares, as named
//! values, and its code as lines, for [`diff`](crate::diff) to compare:
//! object references as paths and names as text, so that they compare
//! equal when only their indices changed.

use crate::class::{Class, Const, Enum, Function, PropertyKind, State, Struct, TextBuffer};
use crate::diff::CodeLine;
use crate::disasm::{self, Listing, Natives, Options};
use crate::{ObjectRef, Package, Result, str_crc};

/// A script object's declaration and code.
pub(crate) struct Declared {
    /// `(name, value)`, in a fixed order for each kind of object.
    pub fields: Vec<(String, String)>,
    /// The lines of its code, if it's a class, state, function or struct.
    pub code: Option<Vec<CodeLine>>,
}

/// Export `export`, a class or a script object (see
/// [`is_script_object`](crate::diff::is_script_object)). With
/// `options.positions`, where its source is too: its line and position in
/// the text, debug information's and asserts' lines, a text buffer's
/// cursor, and the checksums of the source of the classes a class depends
/// on, which change whenever their source does.
pub(crate) fn declared(
    package: &Package,
    export: usize,
    natives: &dyn Natives,
    options: Options,
) -> Result<Declared> {
    let d = Describer {
        package,
        export,
        natives,
        options,
    };
    let entry = &package.exports()[export];
    if entry.class == ObjectRef::Null {
        let (class, _) = package.class(export)?;
        return d.class(&class);
    }
    let start = package.native_start(export)?;
    let mut fields = Vec::new();
    match package.class_name(entry) {
        "Function" => {
            let (function, _) = package.read_native::<Function>(export, start)?;
            return d.function(&function);
        }
        "State" => {
            let (state, _) = package.read_native::<State>(export, start)?;
            return d.state(&state, Vec::new());
        }
        "Struct" => {
            let (structure, _) = package.read_native::<Struct>(export, start)?;
            return d.structure(&structure, Vec::new());
        }
        "Enum" => {
            let (enumeration, _) = package.read_native::<Enum>(export, start)?;
            let names: Vec<&str> = enumeration
                .names
                .iter()
                .map(|n| package.name(n.0 as usize))
                .collect();
            fields.push(field("Names", names.join(", ")));
        }
        "Const" => {
            let (constant, _) = package.read_native::<Const>(export, start)?;
            fields.push(field("Value", constant.value.text()));
        }
        "TextBuffer" => {
            let (buffer, _) = package.read_native::<TextBuffer>(export, start)?;
            let text = buffer.text.text();
            fields.push(field(
                "Text",
                format!(
                    "{} lines, CRC {:#010X}",
                    text.lines().count(),
                    str_crc(&text)
                ),
            ));
            if options.positions {
                fields.push(field("Pos", buffer.pos));
                fields.push(field("Top", buffer.top));
            }
        }
        _ => {
            let decl = package.property_decl(export)?;
            fields.push(field("Type", d.kind(&decl.kind)));
            fields.push(field("ArrayDim", decl.array_dim));
            fields.push(field("PropertyFlags", format!("{:#010X}", decl.flags)));
            fields.push(field("Category", d.name(decl.category.0)));
            if let Some(offset) = decl.rep_offset {
                fields.push(field("RepOffset", offset));
            }
            if let Some(comment) = &decl.comment {
                fields.push(field("Comment", comment.text()));
            }
        }
    }
    Ok(Declared { fields, code: None })
}

fn field(name: &str, value: impl ToString) -> (String, String) {
    (name.to_string(), value.to_string())
}

struct Describer<'a> {
    package: &'a Package,
    export: usize,
    natives: &'a dyn Natives,
    options: Options,
}

impl Describer<'_> {
    fn object(&self, object: ObjectRef) -> String {
        self.package
            .full_path(object)
            .unwrap_or_else(|| "None".to_string())
    }

    fn name(&self, index: i32) -> &str {
        self.package.name(index as usize)
    }

    /// A property's type, with what it refers to.
    fn kind(&self, kind: &PropertyKind) -> String {
        let o = |object: &ObjectRef| self.object(*object);
        match kind {
            PropertyKind::Byte { enumeration } => format!("byte {}", o(enumeration)),
            PropertyKind::Int => "int".to_string(),
            PropertyKind::Bool => "bool".to_string(),
            PropertyKind::Float => "float".to_string(),
            PropertyKind::Object { class } => format!("object {}", o(class)),
            PropertyKind::Class { class, meta_class } => {
                format!("class {} {}", o(class), o(meta_class))
            }
            PropertyKind::Name => "name".to_string(),
            PropertyKind::Str => "string".to_string(),
            PropertyKind::Delegate { function } => format!("delegate {}", o(function)),
            PropertyKind::FixedArray { inner, count } => {
                format!("fixed array {} {}", o(inner), count)
            }
            PropertyKind::Array { inner } => format!("array {}", o(inner)),
            PropertyKind::Map { key, value } => format!("map {} {}", o(key), o(value)),
            PropertyKind::Struct { structure } => format!("struct {}", o(structure)),
            PropertyKind::Pointer => "pointer".to_string(),
        }
    }

    /// The names of a struct's fields, in the order they're linked.
    fn children(&self, structure: &Struct) -> Result<String> {
        let mut names = Vec::new();
        let mut child = structure.children;
        for _ in 0..self.package.exports().len() {
            let ObjectRef::Export(i) = child else {
                break;
            };
            names.push(self.package.object_name(child).expect("an export"));
            child = self.package.next_field(i)?;
        }
        Ok(names.join(", "))
    }

    fn listing(&self, structure: &Struct) -> Listing {
        disasm::disassemble(
            self.package,
            Some(self.export),
            &structure.script,
            self.natives,
            self.options,
        )
        .expect("code that was read can be laid out again")
    }

    /// A struct's fields, after `fields` (its subclass's, which come
    /// first), and its code.
    fn structure(&self, structure: &Struct, fields: Vec<(String, String)>) -> Result<Declared> {
        let listing = self.listing(structure);
        self.structure_with(structure, fields, &listing)
    }

    /// [`structure`](Describer::structure), with its code disassembled.
    fn structure_with(
        &self,
        structure: &Struct,
        mut fields: Vec<(String, String)>,
        listing: &Listing,
    ) -> Result<Declared> {
        fields.push(field("FriendlyName", self.name(structure.friendly_name.0)));
        if let Some(flags) = structure.struct_flags {
            fields.push(field("StructFlags", format!("{:#010X}", flags)));
        }
        fields.push(field("Children", self.children(structure)?));
        fields.push(field("ScriptText", self.object(structure.script_text)));
        if self.options.positions {
            fields.push(field("Line", structure.line));
            fields.push(field("TextPos", structure.text_pos));
        }
        Ok(Declared {
            fields,
            code: Some(
                listing
                    .keys()
                    .into_iter()
                    .zip(listing.lines())
                    .map(|(key, text)| CodeLine { key, text })
                    .collect(),
            ),
        })
    }

    fn function(&self, function: &Function) -> Result<Declared> {
        let mut fields = vec![
            field("FunctionFlags", format!("{:#010X}", function.flags)),
            field("Native", function.native),
            field("OperatorPrecedence", function.operator_precedence),
        ];
        let optional = [
            ("RepOffset", function.rep_offset),
            ("ParmsSize", function.parms_size),
            ("ReturnValueOffset", function.return_value_offset),
            ("NumParms", function.num_parms.map(u16::from)),
        ];
        for (name, value) in optional {
            if let Some(value) = value {
                fields.push(field(name, value));
            }
        }
        self.structure(&function.structure, fields)
    }

    fn state(&self, state: &State, mut fields: Vec<(String, String)>) -> Result<Declared> {
        let listing = self.listing(&state.structure);
        fields.push(field("ProbeMask", format!("{:#018X}", state.probe_mask)));
        fields.push(field("IgnoreMask", format!("{:#018X}", state.ignore_mask)));
        // Where the label table is: none (`INDEX_NONE` as a word), or the
        // `EX_LabelTable`, which a jump never targets.
        let at = usize::from(state.label_table_offset);
        let label_table = match listing.statements.iter().find(|n| n.offset == at) {
            _ if state.label_table_offset == 0xFFFF => "None".to_string(),
            Some(node) if node.op.starts_with("LabelTable") => "LabelTable".to_string(),
            _ => listing.place(at),
        };
        fields.push(field("LabelTable", label_table));
        fields.push(field("StateFlags", format!("{:#010X}", state.state_flags)));
        self.structure_with(&state.structure, fields, &listing)
    }

    fn class(&self, class: &Class) -> Result<Declared> {
        let names = |names: &[crate::archive::NameRef]| -> String {
            let names: Vec<&str> = names.iter().map(|n| self.name(n.0)).collect();
            names.join(", ")
        };
        let mut fields = vec![
            field("ClassFlags", format!("{:#010X}", class.flags)),
            field("ClassGuid", class.guid),
        ];
        let dependencies: Vec<String> = class
            .dependencies
            .iter()
            .map(|d| {
                let deep = if d.deep != 0 { " (deep)" } else { "" };
                format!("{}{}", self.object(d.class), deep)
            })
            .collect();
        fields.push(field("Dependencies", dependencies.join(", ")));
        if self.options.positions {
            let crcs: Vec<String> = class
                .dependencies
                .iter()
                .map(|d| format!("{}={:#010X}", self.object(d.class), d.script_text_crc))
                .collect();
            fields.push(field("DependencyCRCs", crcs.join(", ")));
        }
        fields.push(field("PackageImports", names(&class.package_imports)));
        if let Some(within) = class.within {
            fields.push(field("Within", self.object(within)));
        }
        if let Some(config) = class.config_name {
            fields.push(field("ConfigName", self.name(config.0)));
        }
        if let Some(hidden) = &class.hide_categories {
            fields.push(field("HideCategories", names(hidden)));
        }
        if let Some(size) = class.old_class_record_size {
            fields.push(field("OldClassRecordSize", size));
        }
        self.state(&class.state, fields)
    }
}
