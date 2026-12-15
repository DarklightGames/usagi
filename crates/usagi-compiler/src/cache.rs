//! Packages compiled before, used again when nothing they were made from
//! has changed, as far as they can tell (see `docs/COMPILER.md`, "Reusing
//! packages").
//!
//! A package is made from its sources, the `.ini` files, the compiler, and
//! what it looked up in the packages it asked for. Of a package of the
//! `EditPackages`, only its [`interface`] can be looked up: the code of its
//! functions and states, and their script text, can't, so a change to them
//! leaves the packages that use it as they were, but for the checksums of
//! the script texts in their classes' dependencies, which are worked out
//! again ([`patch_crcs`]).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::Hasher as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use usagi_pkg::archive::{Saver, Serialize};
use usagi_pkg::{
    Class, Const, Enum, Function, ObjectRef, Package, Packages, Property, Request, State, Struct,
    Value,
};

/// A 128-bit digest, as two SipHashes (the standard library's, with fixed
/// keys): it's only compared with digests made by the same compiler, as the
/// compiler's file is in every key.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Digest(pub u128);

impl std::fmt::Display for Digest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

impl std::str::FromStr for Digest {
    type Err = std::num::ParseIntError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        u128::from_str_radix(s, 16).map(Digest)
    }
}

pub(crate) struct Hasher {
    a: std::collections::hash_map::DefaultHasher,
    b: std::collections::hash_map::DefaultHasher,
}

impl Hasher {
    pub fn new() -> Hasher {
        let mut b = std::collections::hash_map::DefaultHasher::new();
        b.write_u64(0x9E37_79B9_7F4A_7C15);
        Hasher {
            a: std::collections::hash_map::DefaultHasher::new(),
            b,
        }
    }

    pub fn bytes(&mut self, bytes: &[u8]) {
        for h in [&mut self.a, &mut self.b] {
            h.write_usize(bytes.len());
            h.write(bytes);
        }
    }

    pub fn str(&mut self, text: &str) {
        self.bytes(text.as_bytes());
    }

    pub fn finish(&self) -> Digest {
        Digest(u128::from(self.a.finish()) << 64 | u128::from(self.b.finish()))
    }
}

/// What a package that was asked for is, as far as a package compiled
/// against it can tell.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Fingerprint {
    /// There was none.
    Missing,
    /// A package of the `EditPackages`: its [`interface`].
    Interface(Digest),
    /// Any other package: its file, its size and when it was changed.
    File {
        len: u64,
        modified: u128,
        path: PathBuf,
    },
}

impl Fingerprint {
    /// A file's, if it can be read.
    pub fn of_file(path: &Path) -> Option<Fingerprint> {
        let meta = std::fs::metadata(path).ok()?;
        let modified = meta
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        Some(Fingerprint::File {
            len: meta.len(),
            modified,
            path: path.to_path_buf(),
        })
    }

    fn write(&self) -> String {
        match self {
            Fingerprint::Missing => "missing".to_string(),
            Fingerprint::Interface(digest) => format!("interface {digest}"),
            Fingerprint::File {
                len,
                modified,
                path,
            } => format!("file {len} {modified} {}", path.display()),
        }
    }

    fn read(text: &str) -> Option<Fingerprint> {
        let (kind, rest) = text.split_once(' ').unwrap_or((text, ""));
        match kind {
            "missing" => Some(Fingerprint::Missing),
            "interface" => rest.parse().ok().map(Fingerprint::Interface),
            "file" => {
                let mut parts = rest.splitn(3, ' ');
                Some(Fingerprint::File {
                    len: parts.next()?.parse().ok()?,
                    modified: parts.next()?.parse().ok()?,
                    path: PathBuf::from(parts.next()?),
                })
            }
            _ => None,
        }
    }
}

/// What a compiled package was made from, besides what its key says: what
/// it asked of the packages, in order, with what each package it asked for
/// was; and its own interface. A package that looked an object up by the
/// order packages were loaded in has none, as its own package was only
/// partly made then.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub interface: Digest,
    pub requests: Vec<(Request, Fingerprint)>,
}

impl Entry {
    fn write(&self) -> String {
        let mut text = format!("interface {}\n", self.interface);
        for (request, fingerprint) in &self.requests {
            let _ = match request {
                Request::Get(name) => writeln!(text, "get {name} {}", fingerprint.write()),
                Request::Add(name) => writeln!(text, "add {name}"),
            };
        }
        text
    }

    fn read(text: &str) -> Option<Entry> {
        let mut lines = text.lines();
        let interface = lines.next()?.strip_prefix("interface ")?.parse().ok()?;
        let mut entry = Entry {
            interface,
            requests: Vec::new(),
        };
        for line in lines {
            if let Some(rest) = line.strip_prefix("get ") {
                let (name, fingerprint) = rest.split_once(' ')?;
                entry.requests.push((
                    Request::Get(name.to_string()),
                    Fingerprint::read(fingerprint)?,
                ));
            } else if let Some(name) = line.strip_prefix("add ") {
                entry
                    .requests
                    .push((Request::Add(name.to_string()), Fingerprint::Missing));
            } else {
                return None;
            }
        }
        Some(entry)
    }
}

/// How many entries are kept for each package: the newest.
const ENTRIES_KEPT: usize = 8;

/// A folder of compiled packages, each with its entry, by package and key.
pub(crate) struct Cache {
    dir: PathBuf,
    /// The compiler's file, in every key.
    pub compiler: String,
    /// Packages' interfaces by their files' fingerprints, worked out once.
    interfaces: std::sync::Mutex<HashMap<String, Digest>>,
}

impl Cache {
    pub fn new(dir: PathBuf) -> Cache {
        let compiler = std::env::current_exe()
            .ok()
            .and_then(|exe| Fingerprint::of_file(&exe))
            .map_or_else(|| "unknown".to_string(), |f| f.write());
        let interfaces = std::fs::read_to_string(dir.join("interfaces"))
            .ok()
            .and_then(|text| {
                let mut lines = text.lines();
                (lines.next()? == compiler).then(|| {
                    lines
                        .filter_map(|line| {
                            let (digest, file) = line.split_once(' ')?;
                            Some((file.to_string(), digest.parse().ok()?))
                        })
                        .collect()
                })
            })
            .unwrap_or_default();
        Cache {
            dir,
            compiler,
            interfaces: std::sync::Mutex::new(interfaces),
        }
    }

    fn folder(&self, package: &str) -> PathBuf {
        self.dir.join(package.to_lowercase())
    }

    /// The packages compiled with `key` that are kept, and their entries,
    /// the newest first.
    pub fn load(&self, package: &str, key: Digest) -> Vec<(Vec<u8>, Entry)> {
        let folder = self.folder(package);
        let prefix = format!("{key}.");
        let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension().is_some_and(|e| e == "txt")
                    && p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with(&prefix))
            })
            .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
            .collect();
        found.sort_by(|a, b| b.cmp(a));
        found
            .into_iter()
            .filter_map(|(_, path)| {
                let entry = Entry::read(&std::fs::read_to_string(&path).ok()?)?;
                let bytes = std::fs::read(path.with_extension("u")).ok()?;
                Some((bytes, entry))
            })
            .collect()
    }

    /// Keeps a package compiled with `key`, and its entry, and forgets the
    /// oldest of the package's beyond [`ENTRIES_KEPT`]. Failing to is only a
    /// missed chance to reuse it.
    pub fn store(&self, package: &str, key: Digest, bytes: &[u8], entry: &Entry) {
        let folder = self.folder(package);
        if std::fs::create_dir_all(&folder).is_err() {
            return;
        }
        let text = entry.write();
        let mut hasher = Hasher::new();
        hasher.str(&text);
        let stem = format!("{key}.{}", hasher.finish());
        // The entry last, so that a package is never kept without its bytes.
        let entry_path = folder.join(format!("{stem}.txt"));
        let _ = std::fs::remove_file(&entry_path);
        if std::fs::write(folder.join(format!("{stem}.u")), bytes).is_err()
            || std::fs::write(&entry_path, text).is_err()
        {
            return;
        }
        let mut kept: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "txt"))
            .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
            .collect();
        kept.sort();
        let excess = kept.len().saturating_sub(ENTRIES_KEPT);
        for (_, path) in kept.into_iter().take(excess) {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(path.with_extension("u"));
        }
    }

    /// The interface of the package in the file whose fingerprint is
    /// `file`, if it's been worked out.
    pub fn interface_of(&self, file: &Fingerprint) -> Option<Digest> {
        self.interfaces
            .lock()
            .expect("lock")
            .get(&file.write())
            .copied()
    }

    /// Remembers the interface of the package in the file whose fingerprint
    /// is `file`.
    pub fn remember_interface(&self, file: &Fingerprint, interface: Digest) {
        let mut interfaces = self.interfaces.lock().expect("lock");
        interfaces.insert(file.write(), interface);
        let mut text = format!("{}\n", self.compiler);
        for (file, digest) in interfaces.iter() {
            let _ = writeln!(text, "{digest} {file}");
        }
        let _ = std::fs::create_dir_all(&self.dir);
        let _ = std::fs::write(self.dir.join("interfaces"), text);
    }
}

/// What the packages compiled against `package` can see of it: each export
/// in order, with its path, class, flags and what it declares, with
/// references as paths. Left out: what code there is in functions, states
/// and classes' replication, where it is in the source, the offsets in it
/// (`LabelTableOffset`, `RepOffset`), classes' dependencies and script
/// text. Nothing that compiles against a package reads them: only the
/// checksum of a class's script text, which [`patch_crcs`] works out again.
/// `probe` finds the declarations of its default properties: a set of
/// packages other than the build's, so that looking in them changes nothing
/// the build sees.
pub(crate) fn interface(package: &Arc<Package>, probe: &Packages) -> Digest {
    let mut hasher = Hasher::new();
    for (i, export) in package.exports().iter().enumerate() {
        hasher.str(&package.reference(ObjectRef::Export(i)));
        hasher.str(&package.reference(export.class));
        hasher.str(&package.reference(export.super_struct));
        hasher.bytes(&export.flags.0.to_le_bytes());
        hasher.str(&describe(package, probe, i));
    }
    hasher.finish()
}

/// The code and where it is, taken out of a struct.
fn clear_struct(structure: &mut Struct) {
    structure.line = 0;
    structure.text_pos = 0;
    structure.script = Default::default();
}

/// Export `i`'s data, as [`interface`] sees it.
fn describe(package: &Arc<Package>, probe: &Packages, i: usize) -> String {
    let export = &package.exports()[i];
    let kind = match export.class {
        ObjectRef::Null => "class".to_string(),
        class => package
            .full_path(class)
            .unwrap_or_default()
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .to_lowercase(),
    };
    let described = (|| -> usagi_pkg::Result<String> {
        let native = |package: &Package| package.native_start(i);
        Ok(match kind.as_str() {
            "class" => {
                let (mut class, _) = package.class(i)?;
                clear_struct(&mut class.state.structure);
                class.state.label_table_offset = 0;
                class.dependencies.clear();
                format!("{class:?} {}", properties(package, probe, i)?)
            }
            "state" => {
                let (mut state, _) = package.read_native::<State>(i, native(package)?)?;
                clear_struct(&mut state.structure);
                state.label_table_offset = 0;
                format!("{state:?}")
            }
            "function" => {
                let (mut function, _) = package.read_native::<Function>(i, native(package)?)?;
                clear_struct(&mut function.structure);
                function.rep_offset = None;
                format!("{function:?}")
            }
            "struct" => {
                let (mut structure, _) = package.read_native::<Struct>(i, native(package)?)?;
                clear_struct(&mut structure);
                format!("{structure:?} {}", properties(package, probe, i)?)
            }
            "enum" => format!("{:?}", package.read_native::<Enum>(i, native(package)?)?.0),
            "const" => format!("{:?}", package.read_native::<Const>(i, native(package)?)?.0),
            // Only its checksum is read, in `patch_crcs`.
            "textbuffer" => String::new(),
            k if k.ends_with("property") => format!("{:?}", package.property_decl(i)?),
            // An object: its tagged properties, and anything after them.
            _ => {
                let mut list = probe.properties(package, i)?;
                let mut text = String::new();
                for property in list.by_ref() {
                    write_property(package, &property?, &mut text);
                }
                let rest = &package.export_data(i)[list.offset()..];
                format!("{text} {}", digest_of(rest))
            }
        })
    })();
    match described {
        Ok(text) => resolve(package, &text),
        // As bytes, which differ whenever anything does.
        Err(e) => format!("unreadable {e} {}", digest_of(package.export_data(i))),
    }
}

/// A digest of `bytes`, for [`describe`]: an export's native data can be
/// large (a font's pages are tens of megabytes), and none of it is a
/// reference that `resolve` would write out.
fn digest_of(bytes: &[u8]) -> Digest {
    let mut hasher = Hasher::new();
    hasher.bytes(bytes);
    hasher.finish()
}

/// Export `i`'s tagged properties.
fn properties(package: &Arc<Package>, probe: &Packages, i: usize) -> usagi_pkg::Result<String> {
    let mut text = String::new();
    for property in probe.properties(package, i)? {
        write_property(package, &property?, &mut text);
    }
    Ok(text)
}

/// A tagged property, without where it is in the data.
fn write_property(package: &Package, property: &Property, out: &mut String) {
    let _ = write!(
        out,
        "{}[{}] {} {:?} = ",
        property.name,
        property.array_index,
        property.kind.name(),
        property.struct_name
    );
    write_value(package, &property.value, out);
    out.push_str("; ");
}

fn write_value(package: &Package, value: &Value, out: &mut String) {
    let _ = match value {
        Value::Byte(v) => write!(out, "b{v}"),
        Value::Int(v) => write!(out, "i{v}"),
        Value::Bool(v) => write!(out, "{v}"),
        Value::Float(v) => write!(out, "f{:08x}", v.to_bits()),
        Value::Object(object) => write!(out, "{}", package.reference(*object)),
        Value::Name(name) => write!(out, "n{name:?}"),
        Value::Str(text) => write!(out, "s{text:?}"),
        Value::Delegate { object, function } => {
            write!(out, "d{} {function:?}", package.reference(*object))
        }
        Value::Vector { x, y, z } => write!(
            out,
            "v{:08x} {:08x} {:08x}",
            x.to_bits(),
            y.to_bits(),
            z.to_bits()
        ),
        Value::Rotator { pitch, yaw, roll } => write!(out, "r{pitch} {yaw} {roll}"),
        Value::Color { r, g, b, a } => write!(out, "c{r} {g} {b} {a}"),
        Value::Struct(properties) => {
            out.push('{');
            for property in properties {
                write_property(package, property, out);
            }
            out.push('}');
            Ok(())
        }
        Value::StructArray(elements) => {
            out.push('[');
            for element in elements {
                out.push('{');
                for property in element {
                    write_property(package, property, out);
                }
                out.push_str("}, ");
            }
            out.push(']');
            Ok(())
        }
        Value::List(values) => {
            out.push('[');
            for value in values {
                write_value(package, value, out);
                out.push_str(", ");
            }
            out.push(']');
            Ok(())
        }
        // Bytes of indexes into the tables, which differ whenever they do.
        Value::Array { len, data } => write!(out, "a{len} {data:?}"),
        Value::Raw(data) => write!(out, "x{data:?}"),
    };
}

/// The debug text of a record with `Export(n)`, `Import(n)` and
/// `NameRef(n)` replaced by the objects and names they stand for.
fn resolve(package: &Package, debug: &str) -> String {
    let mut out = String::with_capacity(debug.len());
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
        let Some(end) = after.find(')') else {
            out.push_str(&rest[i..]);
            break;
        };
        let number: Option<i64> = after[..end].parse().ok();
        let text = match (prefix, number) {
            ("Export(", Some(n)) if (n as usize) < package.exports().len() => {
                package.reference(ObjectRef::Export(n as usize))
            }
            ("Import(", Some(n)) if (n as usize) < package.imports().len() => {
                package.reference(ObjectRef::Import(n as usize))
            }
            ("NameRef(", Some(n)) if n >= 0 && (n as usize) < package.names().len() => {
                format!("'{}'", package.name(n as usize))
            }
            _ => rest[i..i + prefix.len() + end + 1].to_string(),
        };
        out.push_str(&text);
        rest = &after[end + 1..];
    }
    out
}

/// The package in `bytes`, named `name`, with the checksums of the script
/// texts of the classes of other packages that its classes depend on worked
/// out again by `crc` (from a class's path), as compiling it now would. Each
/// class record changed is written again by its type, after checking that
/// it writes back as it was read; it's as big as it was, as a checksum
/// always takes four bytes.
///
/// # Errors
///
/// A class can't be read, or doesn't write back as it was.
pub(crate) fn patch_crcs(
    bytes: &[u8],
    name: &str,
    crc: &mut dyn FnMut(&str) -> u32,
) -> Result<Vec<u8>, String> {
    let mut package = Package::from_bytes(bytes).map_err(|e| e.to_string())?;
    package.name = name.to_string();
    let (version, licensee) = (
        package.summary.version(),
        package.summary.licensee_version(),
    );
    let mut out = bytes.to_vec();
    for i in 0..package.exports().len() {
        if package.exports()[i].class != ObjectRef::Null {
            continue;
        }
        let (original, end) = package.class(i).map_err(|e| e.to_string())?;
        let mut record = original.clone();
        let mut changed = false;
        for dependency in &mut record.dependencies {
            if !matches!(dependency.class, ObjectRef::Import(_)) {
                continue;
            }
            let path = package.full_path(dependency.class).unwrap_or_default();
            let now = if path.eq_ignore_ascii_case("core.class") {
                0
            } else {
                crc(&path)
            };
            if now != dependency.script_text_crc {
                dependency.script_text_crc = now;
                changed = true;
            }
        }
        if !changed {
            continue;
        }
        let (_, start) = package.state_frame(i).map_err(|e| e.to_string())?;
        let at = package.exports()[i].serial_offset.unwrap_or(0) as usize;
        let write = |record: &Class| -> Result<Vec<u8>, String> {
            let mut saver = Saver::new(version, licensee).at(at + start);
            record
                .clone()
                .serialize(&mut saver)
                .map_err(|e| e.to_string())?;
            Ok(saver.into_bytes())
        };
        let place = at + start..at + end;
        if write(&original)? != out[place.clone()] {
            return Err(format!("class {i} doesn't write back as it was read"));
        }
        let patched = write(&record)?;
        if patched.len() != place.len() {
            return Err(format!("class {i} changes size"));
        }
        out[place].copy_from_slice(&patched);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(interface: u128) -> Entry {
        Entry {
            interface: Digest(interface),
            requests: vec![
                (
                    Request::Get("core".into()),
                    Fingerprint::Interface(Digest(7)),
                ),
                (Request::Add("mypkg".into()), Fingerprint::Missing),
                (Request::Get("nope".into()), Fingerprint::Missing),
                (
                    Request::Get("engine".into()),
                    Fingerprint::File {
                        len: 12,
                        modified: 345,
                        path: PathBuf::from("a folder").join("Engine.u"),
                    },
                ),
            ],
        }
    }

    #[test]
    fn entries_are_read_as_they_are_written() {
        let entry = entry(u128::MAX - 1);
        assert_eq!(Entry::read(&entry.write()), Some(entry));
        assert_eq!(Digest(0x1f).to_string().parse::<Digest>(), Ok(Digest(0x1f)));
        for bad in [
            "",
            "interface zz\n",
            "interface 1\nput core missing\n",
            "interface 1\nget core\n",
            "interface 1\nget core lost\n",
            "interface 1\nget core file 1\n",
        ] {
            assert_eq!(Entry::read(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn digests_tell_apart_what_they_hash() {
        let digest = |parts: &[&str]| {
            let mut hasher = Hasher::new();
            for part in parts {
                hasher.str(part);
            }
            hasher.finish()
        };
        assert_eq!(digest(&["ab", "c"]), digest(&["ab", "c"]));
        assert_ne!(digest(&["ab", "c"]), digest(&["a", "bc"]));
    }

    #[test]
    fn packages_are_kept_by_key_newest_first() {
        let dir = tempfile::TempDir::new().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        assert!(cache.load("MyPkg", Digest(1)).is_empty());
        cache.store("MyPkg", Digest(1), b"old", &entry(1));
        std::thread::sleep(std::time::Duration::from_millis(20));
        cache.store("MyPkg", Digest(1), b"new", &entry(2));
        cache.store("MyPkg", Digest(2), b"other", &entry(3));
        let found = cache.load("mypkg", Digest(1));
        assert_eq!(
            found
                .iter()
                .map(|(bytes, entry)| (bytes.as_slice(), entry.interface))
                .collect::<Vec<_>>(),
            [(&b"new"[..], Digest(2)), (&b"old"[..], Digest(1))]
        );
        // Only the newest are kept.
        for i in 0..2 * ENTRIES_KEPT as u128 {
            cache.store("MyPkg", Digest(1), b"more", &entry(10 + i));
        }
        assert!(cache.load("MyPkg", Digest(1)).len() <= ENTRIES_KEPT);
    }

    #[test]
    fn interfaces_are_remembered_for_the_same_compiler() {
        let dir = tempfile::TempDir::new().unwrap();
        let file = Fingerprint::File {
            len: 1,
            modified: 2,
            path: PathBuf::from("Engine.u"),
        };
        let cache = Cache::new(dir.path().to_path_buf());
        assert_eq!(cache.interface_of(&file), None);
        cache.remember_interface(&file, Digest(9));
        assert_eq!(cache.interface_of(&file), Some(Digest(9)));
        assert_eq!(
            Cache::new(dir.path().to_path_buf()).interface_of(&file),
            Some(Digest(9))
        );
        // Another compiler's are forgotten.
        let path = dir.path().join("interfaces");
        let text = std::fs::read_to_string(&path).unwrap();
        let (_, rest) = text.split_once('\n').unwrap();
        std::fs::write(&path, format!("another compiler\n{rest}")).unwrap();
        assert_eq!(
            Cache::new(dir.path().to_path_buf()).interface_of(&file),
            None
        );
    }
}
