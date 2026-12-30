//! The game's cache records (`.ucl` files): the mutators, game types,
//! weapons, crosshairs, vehicles and announcers in packages, which the game
//! lists without loading them. `ucc make` adds those of the packages it
//! compiled (`ExportCachePackage`, `Engine/Src/UnCacheManager.cpp`).
//!
//! `ucc make` loads classes without their config or localization
//! (`GUglyHackFlags`), so what's recorded is the defaults the packages hold,
//! as [`Defaults`] works them out.

use std::sync::Arc;

use usagi_pkg::{ObjectRef, Package, Scope};

use crate::class::CLASS_ABSTRACT;
use crate::dumpint::{CLASS_NO_CACHE_EXPORT, Classes, reference};
use crate::{CompiledClasses, Defaults, Layout, Type, Value, Values};

/// The file for the records of the game's own packages (`EPIC_CACHE`).
pub const DEFAULT_FILE: &str = "CacheRecords.ucl";

/// What `ucc make` records about a class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheRecord {
    /// `Mutator`, `Game`, `Weapon`, `Crosshair`, `Vehicle` or `Announcer`.
    pub kind: &'static str,
    /// What UCC logs as exported: the class's path, or the crosshair's name.
    pub name: String,
    /// The record: `Mutator=(ClassName=...)`.
    pub text: String,
}

/// The classes whose subclasses are recorded, and how
/// (`UCacheManager::CreatePackageEntry`).
type Recorder = fn(&Object) -> Result<Vec<CacheRecord>, String>;
const RECORDED: [(&str, Recorder); 6] = [
    ("Engine.Mutator", mutator),
    ("Engine.GameInfo", game),
    ("Engine.Weapon", weapon),
    ("Engine.CrosshairPack", crosshairs),
    ("Engine.Vehicle", vehicle),
    ("Engine.AnnouncerVoice", announcer),
];

/// The records of the classes in `package`, in its export table's order. An
/// abstract class has none, nor one that's `cacheexempt`, which a subclass
/// doesn't inherit.
///
/// # Errors
///
/// Why a class can't be recorded: it or a superclass can't be found or
/// read, or a value can't be worked out.
pub fn cache_records(
    defaults: &Defaults<&CompiledClasses>,
    package: &Arc<Package>,
) -> Result<Vec<CacheRecord>, String> {
    let mut classes = Classes::new(defaults.source().packages());
    let mut records = Vec::new();
    for (e, export) in package.exports().iter().enumerate() {
        // A class with no data was deleted: it isn't loaded.
        if export.class != ObjectRef::Null || package.export_data(e).is_empty() {
            continue;
        }
        let scope = Scope {
            package: Arc::clone(package),
            export: e,
        };
        let chain = classes.chain(&scope)?;
        if chain[0].1 & (CLASS_ABSTRACT | CLASS_NO_CACHE_EXPORT) != 0 {
            continue;
        }
        let recorder = chain[1..].iter().find_map(|(class, _)| {
            let path = path(class);
            RECORDED
                .iter()
                .find(|(recorded, _)| recorded.eq_ignore_ascii_case(&path))
        });
        if let Some((_, recorder)) = recorder {
            let values = defaults
                .of(&scope)
                .ok_or_else(|| format!("{}'s defaults can't be worked out", reference(&scope)))?;
            records.extend(recorder(&Object {
                path: path(&scope),
                name: package.name(export.object_name),
                values: &values,
            })?);
        }
    }
    Ok(records)
}

/// Whether `ucc make` records the package named `package` in
/// [`DEFAULT_FILE`] rather than in a file of its own: a class listed in
/// `Engine.CacheManager`'s `DefaultContent` has a path that starts with
/// `package`, in any case (`UCacheManager::IsDefaultPackage`). It's the
/// start of the path that's compared, not its package, so `UTV` is one for
/// `UTV2004s.utvMutator`.
///
/// 3369's source compares the file's name, with its `.u`, but the UCCs of
/// Red Orchestra and of OldUnreal's UT2004 compare the package's.
pub fn is_default_package(defaults: &Defaults<&CompiledClasses>, package: &str) -> bool {
    let values = defaults
        .source()
        .find_class("Engine.CacheManager")
        .and_then(|class| defaults.of(&class));
    values.is_some_and(|values| {
        structs(&values, "DefaultContent")
            .filter_map(|content| match content.member("Classes") {
                Some(Value::Array(classes)) => Some(classes),
                _ => None,
            })
            .flatten()
            .any(|class| {
                matches!(class, Value::Str(path) if path
                    .get(..package.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(package)))
            })
    })
}

/// A `.ucl` file: a record on each line (`FCacheFile`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UclFile {
    lines: Vec<String>,
}

impl UclFile {
    pub fn read(text: &str) -> UclFile {
        UclFile {
            lines: lines(text).map(str::to_string).collect(),
        }
    }

    /// Adds a record, in place of the first that's the same up to its first
    /// comma, in any case (`FCacheFile::UpdateItem`): the kind and the
    /// class. Nothing is ever taken out: a class that's gone stays until
    /// the game finds it missing.
    pub fn add(&mut self, record: &str) {
        for line in lines(record) {
            let same = |old: &&mut String| {
                old.find(',').is_some_and(|comma| {
                    line.get(..=comma)
                        .is_some_and(|start| start.eq_ignore_ascii_case(&old[..=comma]))
                })
            };
            match self.lines.iter_mut().find(same) {
                Some(old) => *old = line.to_string(),
                None => self.lines.push(line.to_string()),
            }
        }
    }

    /// The file's text: the lines sorted, by case, with no line end after
    /// the last.
    pub fn write(&self) -> String {
        let mut lines = self.lines.clone();
        lines.sort();
        lines.join("\r\n")
    }
}

/// A text's lines, without the empty ones, which UCC keeps in memory but
/// never writes: they sort first, where it leaves them out.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split(['\r', '\n']).filter(|line| !line.is_empty())
}

/// A class's path, `Package.Class`.
fn path(class: &Scope) -> String {
    class
        .package
        .full_path(ObjectRef::Export(class.export))
        .expect("an export")
}

/// An object of a recorded class, as `StaticConstructObject` makes it: with
/// the class's defaults.
struct Object<'a> {
    /// The class's path.
    path: String,
    /// The class's name.
    name: &'a str,
    values: &'a Values,
}

impl Object<'_> {
    /// The value of a property of the recorded class, declared in C++: the
    /// last with the name, as a subclass's own come first.
    fn get(&self, name: &str) -> Option<&Value> {
        let property = self
            .values
            .layout()
            .properties()
            .iter()
            .rposition(|property| property.name.eq_ignore_ascii_case(name))?;
        self.values.get(property, 0)
    }

    fn unknown(&self, name: &str) -> String {
        format!(
            "Class'{}': the value of {} can't be worked out",
            self.path, name
        )
    }

    fn string(&self, name: &str) -> Result<&str, String> {
        match self.get(name) {
            Some(Value::Str(text)) => Ok(text),
            _ => Err(self.unknown(name)),
        }
    }

    /// `1` or `0`, as a bool is printed with `%i`.
    fn bool(&self, name: &str) -> Result<u8, String> {
        match self.get(name) {
            Some(Value::Bool(value)) => Ok((*value).into()),
            _ => Err(self.unknown(name)),
        }
    }

    /// `,Key=` and the object's path, or nothing for `None`.
    fn optional_object(&self, key: &str, name: &str) -> Result<String, String> {
        match self.get(name) {
            Some(Value::Object(object)) => Ok(object
                .as_ref()
                .map(|object| format!(",{key}={}", object.path))
                .unwrap_or_default()),
            _ => Err(self.unknown(name)),
        }
    }

    /// `,Key=` and where the game finds the localized property `name`
    /// (`Package.Class.Property`), or nothing if its `text` is empty.
    fn localized(&self, key: &str, name: &str, text: &str) -> String {
        match text {
            "" => String::new(),
            _ => format!(",{key}={}.{name}", self.path),
        }
    }

    /// The class's one record.
    fn record(&self, kind: &'static str, rest: &[String]) -> Vec<CacheRecord> {
        vec![CacheRecord {
            kind,
            name: self.path.clone(),
            text: format!("{kind}=(ClassName={}{})", self.path, rest.concat()),
        }]
    }
}

/// `,Key=` and the text, or nothing if it's empty.
fn optional(key: &str, text: &str) -> String {
    match text {
        "" => String::new(),
        _ => format!(",{key}={text}"),
    }
}

/// The text, or `fallback` if it's empty.
fn or<'a>(text: &'a str, fallback: &'a str) -> &'a str {
    if text.is_empty() { fallback } else { text }
}

/// `FallbackName`, and `FallbackDesc`: the description, or else the name.
/// Nothing in them is escaped.
fn fallbacks(name: &str, description: &str) -> String {
    format!(
        ",FallbackName=\"{name}\",FallbackDesc=\"{}\"",
        or(description, name)
    )
}

fn mutator(object: &Object) -> Result<Vec<CacheRecord>, String> {
    let path = &object.path;
    let name = object.string("FriendlyName")?;
    let rest = [
        optional("ConfigMenuClassName", object.string("ConfigMenuClassName")?),
        optional("GroupName", object.string("GroupName")?),
        optional("IconMaterialName", object.string("IconMaterialName")?),
        format!(",FriendlyName={path}.FriendlyName,Description={path}.Description"),
        // Again, if it has one.
        object.localized("FriendlyName", "FriendlyName", name),
        fallbacks(or(name, object.name), object.string("Description")?),
    ];
    Ok(object.record("Mutator", &rest))
}

fn game(object: &Object) -> Result<Vec<CacheRecord>, String> {
    let path = &object.path;
    let acronym = match object.string("Acronym")? {
        "???" => "",
        acronym => acronym,
    };
    let rest = [
        format!(
            ",GameName={path}.GameName,TeamGame={}",
            object.bool("bTeamGame")?
        ),
        optional("GameAcronym", acronym),
        optional("MapPrefix", object.string("MapPrefix")?),
        optional("Screenshot", object.string("ScreenShotName")?),
        optional("MapListClassName", object.string("MapListType")?),
        optional("HUDMenu", object.string("HUDSettingsMenu")?),
        optional("RulesMenu", object.string("RulesMenuType")?),
        format!(",Description={path}.Description"),
        fallbacks(
            or(object.string("GameName")?, object.name),
            object.string("Description")?,
        ),
    ];
    Ok(object.record("Game", &rest))
}

fn weapon(object: &Object) -> Result<Vec<CacheRecord>, String> {
    let name = object.string("ItemName")?;
    let description = object.string("Description")?;
    let rest = [
        object.optional_object("PickupClassName", "PickupClass")?,
        object.optional_object("AttachmentClassName", "AttachmentClass")?,
        object.localized("FriendlyName", "ItemName", name),
        object.localized("Description", "Description", description),
        fallbacks(or(name, object.name), description),
    ];
    Ok(object.record("Weapon", &rest))
}

fn vehicle(object: &Object) -> Result<Vec<CacheRecord>, String> {
    let name = object.string("VehicleNameString")?;
    let description = object.string("VehicleDescription")?;
    let rest = [
        object.localized("FriendlyName", "VehicleNameString", name),
        object.localized("Description", "VehicleDescription", description),
        // Its path, not its name.
        fallbacks(or(name, &object.path), description),
    ];
    Ok(object.record("Vehicle", &rest))
}

fn announcer(object: &Object) -> Result<Vec<CacheRecord>, String> {
    let name = object.string("AnnouncerName")?;
    let rest = [
        format!(",PackageName={}", object.string("SoundPackage")?),
        optional("FallbackPackage", object.string("FallbackSoundPackage")?),
        format!(",EnglishOnly={}", object.bool("bEnglishOnly")?),
        object.localized("FriendlyName", "AnnouncerName", name),
        format!(",FallbackName=\"{}\"", or(name, &object.path)),
    ];
    Ok(object.record("Announcer", &rest))
}

/// One record for each of the pack's crosshairs.
fn crosshairs(object: &Object) -> Result<Vec<CacheRecord>, String> {
    structs(object.values, "Crosshair")
        .map(|crosshair| {
            match (
                crosshair.member("FriendlyName"),
                crosshair.member("CrosshairTexture"),
            ) {
                (Some(Value::Str(name)), Some(Value::Object(texture))) => Ok(CacheRecord {
                    kind: "Crosshair",
                    name: name.clone(),
                    text: format!(
                        "Crosshair=(FriendlyName=\"{name}\",CrosshairTexture={},ClassName={})",
                        texture.as_ref().map_or("None", |texture| &texture.path),
                        object.path
                    ),
                }),
                _ => Err(object.unknown("Crosshair")),
            }
        })
        .collect()
}

/// A struct in a dynamic array.
struct Struct<'a> {
    layout: &'a Layout,
    value: &'a Value,
}

impl<'a> Struct<'a> {
    /// The value of the member named `name`.
    fn member(&self, name: &str) -> Option<&'a Value> {
        let slot = self.layout.slot(self.layout.find(name)?, 0);
        slot.zip(self.value.members())
            .and_then(|(slot, members)| members.get(slot))
    }
}

/// The elements of the dynamic array of structs named `name`: none if
/// there's no such array.
fn structs<'a>(values: &'a Values, name: &str) -> impl Iterator<Item = Struct<'a>> {
    let property = values.layout().find(name);
    let layout = property.and_then(|p| match &values.layout().properties()[p].ty {
        Type::Array(inner) => match &**inner {
            Type::Struct(layout) => Some(&**layout),
            _ => None,
        },
        _ => None,
    });
    let elements = match property.and_then(|p| values.get(p, 0)) {
        Some(Value::Array(elements)) => elements.as_slice(),
        _ => &[],
    };
    layout
        .into_iter()
        .flat_map(move |layout| elements.iter().map(move |value| Struct { layout, value }))
}
