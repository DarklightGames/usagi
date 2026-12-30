//! Localization (`.int`) files, as DumpInt writes them (`IntExport` in
//! `Editor/Src/xEdInt.cpp`): config files read, changed and written as the
//! engine's config cache does (`FConfigFile` and `FConfigCacheIni` in
//! `Core/Inc/FConfigCacheIni.h`), and an object's localized properties as
//! the lines of its section ([`localized`]).
//!
//! The objects a package's file has, and their values, come from wherever
//! classes come from; [`IntExport`] puts their lines together, with what it
//! keeps of the file the package had.

use crate::text::{Flags, export_value};
use crate::types::{CPF_CACHE, Layout, Property, Type};
use crate::value::{Value, Values, identical};

/// One section of a config file: its name and its keys' values, in order.
/// A key may appear more than once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub pairs: Vec<(String, String)>,
}

/// A config file, as the engine holds it: its sections, in the order they
/// were first found or added. Names of sections and keys are matched in any
/// case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigFile {
    pub sections: Vec<Section>,
}

impl ConfigFile {
    /// A file's text, as `FConfigFile::Read` reads it: a line `[Name]`
    /// starts a section (one already found is carried on), and in a section
    /// a line `Key=Value` adds a value, with its trailing spaces and then
    /// its enclosing double quotes taken off. Other lines, and lines before
    /// the first section, are ignored. A NUL ends the text.
    pub fn read(text: &str) -> ConfigFile {
        let text = text.split('\0').next().unwrap_or_default();
        let mut file = ConfigFile::default();
        let mut current = None;
        for line in text.split(['\r', '\n']) {
            if line.len() >= 2 && line.starts_with('[') && line.ends_with(']') {
                let name = &line[1..line.len() - 1];
                current = Some(file.section_index(name));
            } else if let (Some(i), Some((key, value))) = (current, line.split_once('=')) {
                let value = unquote(value.trim_end_matches(' '));
                file.sections[i]
                    .pairs
                    .push((key.to_string(), value.to_string()));
            }
        }
        file
    }

    /// Changes the file by the text of another, as `FConfigFile::Combine`
    /// does to make a mod's configuration from the game's and the mod's
    /// `Default.ini`: `+Key=Value` adds the value unless the key has it (in
    /// any case), `-Key=Value` takes it out, and `Key=Value` replaces the
    /// key's last value, or adds it.
    pub fn combine(&mut self, text: &str) {
        for section in ConfigFile::read(text).sections {
            let i = self.section_index(&section.name);
            let pairs = &mut self.sections[i].pairs;
            for (key, value) in section.pairs {
                let same = |(k, v): &(String, String), key: &str| {
                    k.eq_ignore_ascii_case(key) && v.eq_ignore_ascii_case(&value)
                };
                if let Some(key) = key.strip_prefix('+') {
                    if !pairs.iter().any(|pair| same(pair, key)) {
                        pairs.push((key.to_string(), value));
                    }
                } else if let Some(key) = key.strip_prefix('-') {
                    pairs.retain(|pair| !same(pair, key));
                } else {
                    // The last: the engine's map finds the one added last.
                    match pairs
                        .iter_mut()
                        .rfind(|(k, _)| k.eq_ignore_ascii_case(&key))
                    {
                        Some((_, old)) => *old = value,
                        None => pairs.push((key, value)),
                    }
                }
            }
        }
    }

    /// The section named `name` (in any case).
    pub fn section(&self, name: &str) -> Option<&Section> {
        self.find(name).map(|i| &self.sections[i])
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.sections
            .iter()
            .position(|section| section.name.eq_ignore_ascii_case(name))
    }

    /// The section named `name` (in any case), added at the end if there's
    /// none.
    fn section_index(&mut self, name: &str) -> usize {
        self.find(name).unwrap_or_else(|| {
            self.sections.push(Section {
                name: name.to_string(),
                pairs: Vec::new(),
            });
            self.sections.len() - 1
        })
    }

    /// Sets a key's value, as `FConfigCacheIni::SetString` does: in the
    /// section named `section`, added at the end if there's none, the first
    /// value of `key` is replaced unless it's already `value` in some case,
    /// or `value` is added at the end. Whether the file changed (its
    /// `Dirty`).
    pub fn set_string(&mut self, section: &str, key: &str, value: &str) -> bool {
        let i = self.section_index(section);
        let pairs = &mut self.sections[i].pairs;
        match pairs.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
            None => {
                pairs.push((key.to_string(), value.to_string()));
                true
            }
            Some((_, old)) if !old.eq_ignore_ascii_case(value) => {
                *old = value.to_string();
                true
            }
            Some(_) => false,
        }
    }

    /// Whether two files are the same, as the engine compares them before
    /// it writes one over the other (`TMapBase::operator==`,
    /// `FConfigSection::operator==`): the same sections in the same order,
    /// each with the same keys in the same order, in any case, and the same
    /// values in any case, either of which may be in double quotes.
    pub fn same(&self, other: &ConfigFile) -> bool {
        self.sections.len() == other.sections.len()
            && self.sections.iter().zip(&other.sections).all(|(a, b)| {
                a.name.eq_ignore_ascii_case(&b.name)
                    && a.pairs.len() == b.pairs.len()
                    && a.pairs.iter().zip(&b.pairs).all(|((ka, va), (kb, vb))| {
                        ka.eq_ignore_ascii_case(kb) && same_value(va, vb)
                    })
            })
    }

    /// The file's text, as `FConfigFile::Write` writes it on Windows: each
    /// section's `[Name]`, its `Key=Value` lines and a blank line, each line
    /// ending in CR LF. Values are written as they are, without quotes of
    /// their own.
    pub fn write(&self) -> String {
        let mut text = String::new();
        for section in &self.sections {
            text.push('[');
            text.push_str(&section.name);
            text.push_str("]\r\n");
            for (key, value) in &section.pairs {
                text.push_str(key);
                text.push('=');
                text.push_str(value);
                text.push_str("\r\n");
            }
            text.push_str("\r\n");
        }
        text
    }
}

/// A value with its enclosing double quotes taken off, as
/// `FConfigFile::Read` does. A lone `"` is both quotes, which leaves
/// nothing.
fn unquote(value: &str) -> &str {
    if value.starts_with('"') && value.ends_with('"') {
        value.get(1..value.len() - 1).unwrap_or_default()
    } else {
        value
    }
}

/// Whether two values are the same for `FConfigSection::operator==`: in any
/// case, or once one's enclosing quotes are taken off (`HasQuotes`).
fn same_value(a: &str, b: &str) -> bool {
    let quoted = |v: &str| v.starts_with('"') && v.ends_with('"');
    a.eq_ignore_ascii_case(b)
        || (quoted(a) && unquote(a).eq_ignore_ascii_case(b))
        || (quoted(b) && unquote(b).eq_ignore_ascii_case(a))
}

/// A file's bytes as text, as `appLoadFileToString` reads them: UTF-16 if
/// they start with its byte order mark (and are of an even length),
/// otherwise single bytes (Latin-1).
pub fn decode(bytes: &[u8]) -> String {
    let utf16 = |unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| unit([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    };
    if bytes.len() >= 2 && bytes.len() % 2 == 0 {
        match bytes[..2] {
            [0xff, 0xfe] => return utf16(u16::from_le_bytes),
            [0xfe, 0xff] => return utf16(u16::from_be_bytes),
            _ => {}
        }
    }
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// Text as `appSaveStringToFile` saves it: single bytes (Latin-1) if every
/// character fits in one, otherwise UTF-16 (little-endian) after its byte
/// order mark.
pub fn encode(text: &str) -> Vec<u8> {
    match text
        .chars()
        .map(u8::try_from)
        .collect::<Result<Vec<u8>, _>>()
    {
        Ok(bytes) => bytes,
        Err(_) => [0xff, 0xfe]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect(),
    }
}

/// Whether a value is a number to DumpInt (`FString::IsNumeric`), which
/// writes it without quotes: digits, with at most one `.` and one `-`
/// anywhere among them.
pub fn is_numeric(value: &str) -> bool {
    let mut dot = false;
    let mut dash = false;
    !value.is_empty()
        && value.chars().all(|c| match c {
            '.' => !std::mem::replace(&mut dot, true),
            '-' => !std::mem::replace(&mut dash, true),
            c => c.is_ascii_digit(),
        })
}

/// The sections DumpInt keeps from the file a package had, which it doesn't
/// export itself (`StandardSections` in `IntExport`); the sections of the
/// package's commandlets follow them.
pub const STANDARD_SECTIONS: &[&str] = &[
    "DecoText",
    "Errors",
    "General",
    "KeyNames",
    "Language",
    "Progress",
    "Public",
    "Query",
    "TcpNetDriver",
    "UpgradeDrivers",
    "UdpBeacon",
];

/// What an object's values are compared with, to leave out those it
/// inherits.
#[derive(Debug, Clone, Copy)]
pub enum Against<'a> {
    /// A class's: its superclass's defaults, if it has a superclass. A
    /// property the class declares itself is never left out.
    Superclass(Option<&'a Values>),
    /// An object's: its class's defaults, which have every property it has.
    Class(&'a Values),
}

/// Why an object's lines can't be worked out: a localized property whose
/// type or value is unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unknown {
    /// The key it would have.
    pub key: String,
}

/// The lines an object's localized properties give its section
/// (`IntExportStruct` and `IntExportProp`), in the order the engine goes
/// through them: `(key, value)`, with the value as text, delimited.
///
/// Every element of every localized property is a line, and each member of
/// a struct one of its own (`Prop.Member`, `Prop[1].Member[2]`), unless it's
/// the same as what it's compared with ([`Against`]), or its text is empty.
/// `prefix` starts every key (`SubObject.Prop`, for an object localized by
/// its own name).
///
/// `cache_export` is DumpInt's exception for the cache: a class whose
/// superclass is `NoCacheExport` and which isn't itself exports a value
/// that's the same as its superclass's if the property is `CPF_Cache`, or a
/// struct's member.
pub fn localized(
    values: &Values,
    against: Against<'_>,
    cache_export: bool,
    prefix: Option<&str>,
) -> Result<Vec<(String, String)>, Unknown> {
    let mut lines = Vec::new();
    let layout = values.layout();
    for (i, property) in layout.properties().iter().enumerate() {
        if !localized_or_unknown(property) {
            continue;
        }
        for index in 0..property.array_dim {
            let key = key(prefix, property, index);
            let value = values.get(i, index).expect("in the layout");
            let default = match against {
                Against::Superclass(parent) => {
                    parent.and_then(|parent| values.inherited(parent, i, index))
                }
                Against::Class(class) => class.get(i, index),
            };
            let element = Element {
                property,
                value,
                default,
                in_struct: false,
            };
            export_element(&mut lines, &key, element, cache_export)?;
        }
    }
    Ok(lines)
}

/// An element of a property, to export.
struct Element<'a> {
    property: &'a Property,
    value: &'a Value,
    default: Option<&'a Value>,
    in_struct: bool,
}

/// Whether a property is to be looked at: it's localized, or its type is
/// unknown, so it may be.
fn localized_or_unknown(property: &Property) -> bool {
    property.is_localized() || has_unknown(&property.ty)
}

fn has_unknown(ty: &Type) -> bool {
    match ty {
        Type::Unknown => true,
        Type::Array(inner) => has_unknown(inner),
        Type::Struct(layout) => layout.properties().iter().any(|p| has_unknown(&p.ty)),
        _ => false,
    }
}

/// A line's key: `Name` or `Name[1]`, after `prefix` and a `.`.
fn key(prefix: Option<&str>, property: &Property, index: usize) -> String {
    let mut key = match prefix {
        Some(prefix) => format!("{}.", prefix),
        None => String::new(),
    };
    key.push_str(&property.name);
    if property.array_dim > 1 {
        key.push_str(&format!("[{}]", index));
    }
    key
}

/// `IntExportProp`: a struct's localized members, each on its own line, or
/// any other value on one line.
fn export_element(
    lines: &mut Vec<(String, String)>,
    key: &str,
    element: Element<'_>,
    cache_export: bool,
) -> Result<(), Unknown> {
    let unknown = || Unknown {
        key: key.to_string(),
    };
    let Element {
        property,
        value,
        default,
        in_struct,
    } = element;
    if let Type::Struct(layout) = &property.ty {
        let slots = struct_slots(layout, value).ok_or_else(unknown)?;
        let defaults = match default {
            Some(default) => Some(struct_slots(layout, default).ok_or_else(unknown)?),
            None => None,
        };
        for (i, member) in layout.properties().iter().enumerate() {
            if !localized_or_unknown(member) {
                continue;
            }
            for index in 0..member.array_dim {
                let slot = layout.slot(i, index).expect("in the layout");
                let element = Element {
                    property: member,
                    value: &slots[slot],
                    default: defaults.map(|defaults| &defaults[slot]),
                    in_struct: true,
                };
                export_element(
                    lines,
                    &self::key(Some(key), member, index),
                    element,
                    cache_export,
                )?;
            }
        }
        return Ok(());
    }
    if !is_known(value) || has_unknown(&property.ty) {
        return Err(unknown());
    }
    if let Some(default) = default {
        match identical(&property.ty, value, default) {
            None => return Err(unknown()),
            Some(true) if !(cache_export && (property.flags & CPF_CACHE != 0 || in_struct)) => {
                return Ok(());
            }
            Some(_) => {}
        }
    }
    let flags = Flags {
        delimited: true,
        localized_only: true,
    };
    let text = export_value(&property.ty, value, None, flags);
    if !text.is_empty() && !text.eq_ignore_ascii_case("\"\"") {
        lines.push((key.to_string(), text));
    }
    Ok(())
}

/// A struct's slots, if the value is one of the layout's.
fn struct_slots<'v>(layout: &Layout, value: &'v Value) -> Option<&'v [Value]> {
    match value {
        Value::Struct(slots) if slots.len() == layout.slots() => Some(slots),
        _ => None,
    }
}

/// Whether nothing in a value is unknown.
fn is_known(value: &Value) -> bool {
    match value {
        Value::Unknown => false,
        Value::Struct(values) | Value::Array(values) => values.iter().all(is_known),
        _ => true,
    }
}

/// A package's localization file, put together as `IntExport` does: the
/// sections it keeps from the file the package had, then each object's
/// lines, set in the order of the objects' paths.
#[derive(Debug, Clone)]
pub struct IntExport {
    /// The file being put together (the engine's `.int.tmp`), once there's
    /// anything in it.
    file: Option<ConfigFile>,
    dirty: bool,
    properties: usize,
}

impl IntExport {
    /// Starts a package's file. `existing` is the file it had, if any:
    /// its [standard sections](STANDARD_SECTIONS), and those named in
    /// `commandlets` (the package's commandlet classes), are kept, through
    /// the text the engine writes them as and reads them back from.
    pub fn new(existing: Option<&ConfigFile>, commandlets: &[&str]) -> IntExport {
        let mut kept = String::new();
        if let Some(existing) = existing {
            for name in STANDARD_SECTIONS.iter().chain(commandlets) {
                let Some(section) = existing.section(name) else {
                    continue;
                };
                if !kept.is_empty() {
                    kept.push_str("\r\n");
                }
                kept.push_str(&format!("[{}]\r\n", name));
                for (key, value) in &section.pairs {
                    let quote = if is_numeric(value) { "" } else { "\"" };
                    kept.push_str(&format!("{}={}{}{}\r\n", key, quote, value, quote));
                }
            }
        }
        IntExport {
            file: (!kept.is_empty()).then(|| ConfigFile::read(&kept)),
            dirty: false,
            properties: 0,
        }
    }

    /// Sets an object's lines in its section.
    pub fn add(&mut self, section: &str, lines: &[(String, String)]) {
        for (key, value) in lines {
            let file = self.file.get_or_insert_with(ConfigFile::default);
            self.dirty |= file.set_string(section, key, value);
            self.properties += 1;
        }
    }

    /// How many lines were set ("Exported N properties").
    pub fn properties(&self) -> usize {
        self.properties
    }

    /// The file to write over `existing` (the file the package had, if
    /// any), if the engine writes one: when something was set, and the file
    /// isn't the [same](ConfigFile::same) as before.
    pub fn finish(self, existing: Option<&ConfigFile>) -> Option<ConfigFile> {
        let file = self.file?;
        let empty = ConfigFile::default();
        (self.dirty && !file.same(existing.unwrap_or(&empty))).then_some(file)
    }
}
