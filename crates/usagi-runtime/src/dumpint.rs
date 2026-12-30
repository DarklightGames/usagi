//! A package's localization (`.int`) file, as DumpInt exports it
//! (`UDumpIntCommandlet` and `IntExport` in `Editor/Src/xEdInt.cpp`): its
//! localized classes' defaults, and the localized properties of the objects
//! in it, worked out as [`Defaults`] works them out, put together by
//! [`localization`].

use std::collections::HashMap;
use std::sync::Arc;

use usagi_pkg::{ObjectRef, Package, Packages, Scope};

use crate::localization::{self, Against, ConfigFile, IntExport, Unknown};
use crate::{ClassSource, CompiledClasses, Defaults, MAX_CHAIN, Values};

/// `CLASS_Localized`: the class has localized properties. A class inherits
/// it (`CLASS_Inherit`).
const CLASS_LOCALIZED: u32 = 0x0000_0020;
/// `CLASS_NoCacheExport` (`cacheexempt`): the class has no cache record.
pub(crate) const CLASS_NO_CACHE_EXPORT: u32 = 0x0080_0000;
/// `RF_PerObjectLocalized`: the object is localized by its own name.
const RF_PER_OBJECT_LOCALIZED: u32 = 0x0000_0100;
/// `RF_NotForClient` and `RF_NotForServer`: DumpInt leaves the object out.
const RF_NOT_FOR_CLIENT_OR_SERVER: u32 = 0x0030_0000;

/// What exporting a package's localization comes to.
#[derive(Debug, Clone, PartialEq)]
pub struct IntDump {
    /// The file to write, if DumpInt writes one: something was exported,
    /// and it isn't the same as the file the package had.
    pub file: Option<ConfigFile>,
    /// How many values were exported ("Exported N properties").
    pub properties: usize,
}

/// An object that DumpInt exports.
enum Object {
    /// A localized class: its defaults, in its own section, and whether
    /// the cache's exception applies (see [`localization::localized`]): its
    /// superclass is `NoCacheExport` and it isn't.
    Class { scope: Scope, cache_export: bool },
    /// An object in a class, localized by its own name: its values, in the
    /// class's section, each key after its name.
    SubObject {
        export: usize,
        /// The class it's in.
        outer: usize,
        class: Scope,
    },
    /// Any other object, if instances are exported: its values, in a
    /// section of its own name.
    Instance { export: usize, class: Scope },
}

/// A package's localization, as DumpInt exports it: its localized classes'
/// defaults and, if `instances` (as DumpInt does for packages that aren't
/// `.u` files), its other objects' localized values. `existing` is the file
/// the package had: DumpInt keeps some of its sections, and writes nothing if
/// what it exports is the same.
///
/// # Errors
///
/// Why the file can't be worked out: a class, or the class of an object to
/// export, can't be found or read, or a localized value can't be worked
/// out.
pub fn dump_int(
    defaults: &Defaults<&CompiledClasses>,
    package: &Arc<Package>,
    existing: Option<&ConfigFile>,
    instances: bool,
) -> Result<IntDump, String> {
    let packages = &**defaults.source().packages();
    let mut classes = Classes::new(packages);
    let exports = package.exports();
    let mut commandlets = Vec::new();
    let mut objects = Vec::new();
    for (e, export) in exports.iter().enumerate() {
        let left_out = export.flags.0 & RF_NOT_FOR_CLIENT_OR_SERVER != 0;
        let object = if export.class == ObjectRef::Null {
            // A class with no data was deleted: it isn't loaded.
            if package.export_data(e).is_empty() {
                continue;
            }
            let scope = Scope {
                package: Arc::clone(package),
                export: e,
            };
            let chain = classes.chain(&scope)?;
            if chain.iter().any(|(class, _)| is_commandlet(class)) {
                commandlets.push(package.name(export.object_name));
            }
            let localized = chain.iter().any(|(_, flags)| flags & CLASS_LOCALIZED != 0);
            if left_out || !localized {
                continue;
            }
            let no_cache = |i: usize| {
                chain
                    .get(i)
                    .is_some_and(|(_, flags)| flags & CLASS_NO_CACHE_EXPORT != 0)
            };
            let cache_export = no_cache(1) && !no_cache(0);
            Object::Class {
                scope,
                cache_export,
            }
        } else {
            let in_class = match export.outer {
                ObjectRef::Export(outer) if exports[outer].class == ObjectRef::Null => Some(outer),
                _ => None,
            };
            let exported = if in_class.is_some() {
                export.flags.0 & RF_PER_OBJECT_LOCALIZED != 0
            } else {
                instances
            };
            if left_out || !exported {
                continue;
            }
            let class = packages
                .resolve(package, export.class)
                .ok_or_else(|| format!("{} can't be found", class_of(package, e)))?;
            let chain = classes.chain(&class)?;
            if !chain.iter().any(|(_, flags)| flags & CLASS_LOCALIZED != 0) {
                continue;
            }
            if let Some(outer) = in_class {
                Object::SubObject {
                    export: e,
                    outer,
                    class,
                }
            } else {
                Object::Instance { export: e, class }
            }
        };
        let path = package.path(ObjectRef::Export(e)).expect("an export");
        objects.push((path, object));
    }
    objects.sort_by(|(a, _), (b, _)| a.cmp(b));

    let mut int = IntExport::new(existing, &commandlets);
    for (_, object) in &objects {
        let (section, lines) = object_lines(defaults, package, object)?;
        int.add(section, &lines);
    }
    Ok(IntDump {
        properties: int.properties(),
        file: int.finish(existing),
    })
}

/// An object's section and lines.
fn object_lines<'p>(
    defaults: &Defaults<&CompiledClasses>,
    package: &'p Arc<Package>,
    object: &Object,
) -> Result<(&'p str, Vec<(String, String)>), String> {
    let name = |export: usize| package.name(package.exports()[export].object_name);
    let unknown = |export: usize| {
        let reference = package.reference(ObjectRef::Export(export));
        move |Unknown { key }| format!("{}: the value of {} can't be worked out", reference, key)
    };
    match object {
        Object::Class {
            scope,
            cache_export,
        } => {
            let (values, parent) = defaults
                .with_parent(scope)
                .ok_or_else(|| format!("{}'s defaults can't be worked out", reference(scope)))?;
            let lines = localization::localized(
                &values,
                Against::Superclass(parent.as_deref()),
                *cache_export,
                None,
            )
            .map_err(unknown(scope.export))?;
            Ok((name(scope.export), lines))
        }
        Object::SubObject { export, class, .. } | Object::Instance { export, class } => {
            let class_defaults = defaults
                .of(class)
                .ok_or_else(|| format!("{}'s defaults can't be worked out", reference(class)))?;
            let mut values = Values::clone(&class_defaults);
            let own = Scope {
                package: Arc::clone(package),
                export: *export,
            };
            defaults.source().apply(&own, &mut values).ok_or_else(|| {
                format!(
                    "{}'s properties can't be read",
                    package.reference(ObjectRef::Export(*export))
                )
            })?;
            let (section, prefix) = match object {
                Object::SubObject { outer, .. } => (name(*outer), Some(name(*export))),
                _ => (name(*export), None),
            };
            let lines =
                localization::localized(&values, Against::Class(&class_defaults), false, prefix)
                    .map_err(unknown(*export))?;
            Ok((section, lines))
        }
    }
}

/// A class as UnrealScript refers to it.
pub(crate) fn reference(scope: &Scope) -> String {
    scope.package.reference(ObjectRef::Export(scope.export))
}

/// The class of export `export`, as the package refers to it.
fn class_of(package: &Package, export: usize) -> String {
    package.reference(package.exports()[export].class)
}

/// Whether a class is `Core.Commandlet`.
fn is_commandlet(class: &Scope) -> bool {
    class.package.name.eq_ignore_ascii_case("Core")
        && class
            .package
            .object_name(ObjectRef::Export(class.export))
            .is_some_and(|name| name.eq_ignore_ascii_case("Commandlet"))
}

/// Classes' own flags, each read once.
pub(crate) struct Classes<'p> {
    packages: &'p Packages,
    flags: HashMap<(String, usize), u32>,
}

impl<'p> Classes<'p> {
    pub(crate) fn new(packages: &'p Packages) -> Classes<'p> {
        Classes {
            packages,
            flags: HashMap::new(),
        }
    }

    /// A class and its superclasses, nearest first, with each one's own
    /// flags.
    pub(crate) fn chain(&mut self, class: &Scope) -> Result<Vec<(Scope, u32)>, String> {
        let mut chain = Vec::new();
        let mut current = class.clone();
        for _ in 0..MAX_CHAIN {
            let flags = self.flags(&current)?;
            let parent = self.packages.superclass(&current);
            chain.push((current, flags));
            match parent {
                Some(Some(parent)) => current = parent,
                Some(None) => return Ok(chain),
                None => {
                    let (last, _) = chain.last().expect("not empty");
                    return Err(format!(
                        "the superclass of {} can't be found",
                        reference(last)
                    ));
                }
            }
        }
        Err(format!(
            "{}'s superclasses extend each other in a loop",
            reference(class)
        ))
    }

    fn flags(&mut self, class: &Scope) -> Result<u32, String> {
        let key = (class.package.name.to_lowercase(), class.export);
        if let Some(&flags) = self.flags.get(&key) {
            return Ok(flags);
        }
        let flags = class
            .package
            .class(class.export)
            .map_err(|e| format!("{} can't be read: {}", reference(class), e))?
            .0
            .flags;
        self.flags.insert(key, flags);
        Ok(flags)
    }
}
