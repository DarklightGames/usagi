//! A package's localization file, as DumpInt exports it.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use common::builder::*;
use tempfile::TempDir;
use usagi_pkg::{ObjectRef, Package, Packages, PropertyKind, SearchPath};
use usagi_runtime::localization::{ConfigFile, Section};
use usagi_runtime::{CompiledClasses, Defaults, IntDump, dump_int};

const CLASS_LOCALIZED: u32 = 0x20;
const CLASS_NO_CACHE_EXPORT: u32 = 0x0080_0000;
const CPF_LOCALIZED: u32 = 0x8000;
const CPF_CACHE: u32 = 0x0100_0000;
const RF_PER_OBJECT_LOCALIZED: u32 = 0x100;
const RF_NOT_FOR_CLIENT: u32 = 0x0010_0000;

/// A string's value: its length with its NUL, its bytes and the NUL.
fn string(text: &str) -> Vec<u8> {
    [
        common::index(text.len() as i32 + 1),
        text.as_bytes().to_vec(),
        vec![0],
    ]
    .concat()
}

fn title(b: &mut Builder, text: &str) -> Vec<u8> {
    b.simple("Title", STR, &string(text))
}

/// An object's data: its tagged properties and the `None` that ends them.
fn object_data(props: Vec<u8>) -> Vec<u8> {
    [props, vec![0]].concat()
}

/// `Base`, a localized class with no superclass: a localized `Title`, a
/// localized `Code` that's `CPF_Cache`, and `Hidden`, which isn't
/// localized. Its reference.
fn base(b: &mut Builder) -> i32 {
    let base = b.export(0, 0, "Base");
    let hidden = b.property(base, "Hidden", PropertyKind::Int, 1, 0, 0);
    let code = b.property(
        base,
        "Code",
        PropertyKind::Str,
        1,
        CPF_LOCALIZED | CPF_CACHE,
        hidden,
    );
    let title_prop = b.property(base, "Title", PropertyKind::Str, 1, CPF_LOCALIZED, code);
    let mut defaults = title(b, "Base");
    defaults.extend(b.simple("Code", STR, &string("C")));
    defaults.extend(b.simple("Hidden", INT, &ints(&[1])));
    b.set_class_with_flags(base, 0, title_prop, defaults, CLASS_LOCALIZED);
    base
}

/// Runs DumpInt on `file` in `dir`, with the other packages there.
fn dump(
    dir: &TempDir,
    file: &str,
    existing: Option<&ConfigFile>,
    instances: bool,
) -> Result<IntDump, String> {
    let packages = Packages::new(vec![SearchPath::from_pattern(dir.path(), "*.u")]);
    let package = packages.add(Package::read(&dir.path().join(file)).unwrap());
    let classes = CompiledClasses::new(std::sync::Arc::new(packages));
    let defaults = Defaults::new(&classes);
    dump_int(&defaults, &package, existing, instances)
}

fn section(name: &str, lines: &[(&str, &str)]) -> Section {
    Section {
        name: name.to_string(),
        pairs: lines
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    }
}

/// `Game.u`: localized classes, objects in them and outside them, and
/// classes and objects DumpInt leaves out.
fn game(dir: &TempDir) {
    let mut b = Builder::new();
    // Before `Base` in the table, but after it in the file.
    let zed = b.export(0, 0, "Zed");
    let base = base(&mut b);
    let defaults = title(&mut b, "Z");
    b.set_class(zed, base, 0, defaults);

    // `Derived` declares `Motto`, and changes `Title`.
    let derived = b.export(0, 0, "Derived");
    let motto = b.property(derived, "Motto", PropertyKind::Str, 1, CPF_LOCALIZED, 0);
    let mut defaults = title(&mut b, "Derived");
    defaults.extend(b.simple("Motto", STR, &string("Mine")));
    b.set_class(derived, base, motto, defaults);
    // `Same` changes nothing localized.
    let defaults = b.simple("Hidden", INT, &ints(&[2]));
    b.class("Same", base, 0, defaults);
    // A class that isn't localized, though its property is.
    let plain = b.export(0, 0, "Plain");
    let word = b.property(plain, "Word", PropertyKind::Str, 1, CPF_LOCALIZED, 0);
    let defaults = b.simple("Word", STR, &string("w"));
    b.set_class(plain, 0, word, defaults);
    // A class left out for the client.
    let defaults = title(&mut b, "Left out");
    let left_out = b.class("LeftOut", base, 0, defaults);
    b.set_flags(left_out, PUBLIC | RF_NOT_FOR_CLIENT);
    // A deleted class, with no data.
    b.export(0, 0, "Deleted");
    // A class whose superclass is `NoCacheExport`, and one that is too.
    let no_cache = b.export(0, 0, "NoCache");
    b.set_class_with_flags(no_cache, base, 0, Vec::new(), CLASS_NO_CACHE_EXPORT);
    b.class("Cached", no_cache, 0, Vec::new());
    let also = b.export(0, 0, "AlsoNoCache");
    b.set_class_with_flags(also, no_cache, 0, Vec::new(), CLASS_NO_CACHE_EXPORT);

    // Objects in `Base`: one localized by its own name, one that isn't, and
    // one whose class isn't localized.
    let button = b.export(derived, base, "Button");
    let data = object_data(title(&mut b, "Click"));
    b.set_data(button, data);
    b.set_flags(button, PUBLIC | RF_PER_OBJECT_LOCALIZED);
    let quiet = b.export(derived, base, "Quiet");
    let data = object_data(title(&mut b, "Shh"));
    b.set_data(quiet, data);
    let word_object = b.export(plain, base, "WordObject");
    b.set_data(word_object, object_data(Vec::new()));
    b.set_flags(word_object, PUBLIC | RF_PER_OBJECT_LOCALIZED);
    // An object outside any class, and one left out for the client.
    let thing = b.export(derived, 0, "Thing");
    let data = object_data(b.simple("Motto", STR, &string("Other")));
    b.set_data(thing, data);
    let gone = b.export(derived, 0, "GoneThing");
    let data = object_data(b.simple("Motto", STR, &string("Gone")));
    b.set_data(gone, data);
    b.set_flags(gone, PUBLIC | RF_NOT_FOR_CLIENT);
    b.write(dir.path(), "Game.u");
}

#[test]
fn a_package_exports_its_localized_classes_and_objects() {
    let dir = TempDir::new().unwrap();
    game(&dir);
    let dump = dump(&dir, "Game.u", None, false).unwrap();
    assert_eq!(dump.properties, 7);
    assert_eq!(
        dump.file.unwrap().sections,
        [
            section(
                "Base",
                &[
                    ("Title", "\"Base\""),
                    ("Code", "\"C\""),
                    // In its class's section, after its name.
                    ("Button.Title", "\"Click\""),
                ]
            ),
            // The superclass is `NoCacheExport` and the class isn't: its
            // `CPF_Cache` value is exported though it's the same.
            section("Cached", &[("Code", "\"C\"")]),
            section(
                "Derived",
                &[("Motto", "\"Mine\""), ("Title", "\"Derived\"")]
            ),
            section("Zed", &[("Title", "\"Z\"")]),
        ]
    );

    // With instances, the object outside a class has a section of its own.
    let dump = self::dump(&dir, "Game.u", None, true).unwrap();
    let file = dump.file.unwrap();
    assert_eq!(
        file.section("Thing"),
        Some(&section("Thing", &[("Motto", "\"Other\"")]))
    );
    assert_eq!(dump.properties, 8);

    // The same as before: nothing is written.
    let dump = self::dump(&dir, "Game.u", Some(&file), true).unwrap();
    assert_eq!(dump.file, None);
    assert_eq!(dump.properties, 8);
}

#[test]
fn a_package_with_nothing_localized_exports_nothing() {
    let dir = TempDir::new().unwrap();
    let mut b = Builder::new();
    b.class("Lonely", 0, 0, Vec::new());
    b.write(dir.path(), "Quiet.u");
    let dump = dump(&dir, "Quiet.u", None, true).unwrap();
    assert_eq!(
        dump,
        IntDump {
            file: None,
            properties: 0
        }
    );
}

#[test]
fn commandlets_keep_their_sections() {
    let dir = TempDir::new().unwrap();
    let mut b = Builder::new();
    // `Core.Commandlet`, and a commandlet that extends it.
    let commandlet = b.export(0, 0, "Commandlet");
    let help = b.property(
        commandlet,
        "HelpCmd",
        PropertyKind::Str,
        1,
        CPF_LOCALIZED,
        0,
    );
    b.set_class_with_flags(commandlet, 0, help, Vec::new(), CLASS_LOCALIZED);
    let defaults = b.simple("HelpCmd", STR, &string("mine"));
    b.class("MyCommandlet", commandlet, 0, defaults);
    b.write(dir.path(), "Core.u");
    let existing = ConfigFile {
        sections: vec![
            section(
                "MyCommandlet",
                &[("HelpCmd", "old"), ("HelpOneLiner", "Kept")],
            ),
            section("Commandlet", &[("HelpCmd", "base")]),
            section("Other", &[("A", "1")]),
            section("Public", &[("Object", "(Name=Core.MyCommandlet)")]),
        ],
    };
    let dump = dump(&dir, "Core.u", Some(&existing), false).unwrap();
    assert_eq!(
        dump.file.unwrap().sections,
        [
            section("Public", &[("Object", "(Name=Core.MyCommandlet)")]),
            section("Commandlet", &[("HelpCmd", "base")]),
            section(
                "MyCommandlet",
                &[("HelpCmd", "\"mine\""), ("HelpOneLiner", "Kept")]
            ),
        ]
    );
}

/// A package with `Base` and what `add` adds; DumpInt's error for it.
fn error(instances: bool, add: impl FnOnce(&mut Builder, i32)) -> String {
    let dir = TempDir::new().unwrap();
    let mut b = Builder::new();
    let base = base(&mut b);
    add(&mut b, base);
    b.write(dir.path(), "Bad.u");
    dump(&dir, "Bad.u", None, instances).unwrap_err()
}

#[test]
fn classes_that_cant_be_read_are_errors() {
    // A superclass that can't be found.
    let e = error(false, |b, _| {
        let nowhere = b.package("Nowhere");
        let gone = b.import("Core", "Class", nowhere, "Gone");
        b.class("Orphan", gone, 0, Vec::new());
    });
    assert_eq!(e, "the superclass of Class'Bad.Orphan' can't be found");
    // Classes that extend each other.
    let e = error(false, |b, _| {
        let a = b.export(0, 0, "A");
        let c = b.class("C", a, 0, Vec::new());
        b.set_class(a, c, 0, Vec::new());
    });
    assert_eq!(e, "Class'Bad.A''s superclasses extend each other in a loop");
    // A class cut short.
    let e = error(false, |b, _| {
        let short = b.export(0, 0, "Short");
        b.set_data(short, vec![0, 0]);
    });
    assert!(e.starts_with("Class'Bad.Short' can't be read: "), "{}", e);
    // An object whose class can't be found.
    let e = error(true, |b, _| {
        let nowhere = b.package("Nowhere");
        let gone = b.import("Core", "Class", nowhere, "Gone");
        let object = b.export(gone, 0, "Lost");
        b.set_data(object, object_data(Vec::new()));
    });
    assert_eq!(e, "Class'Nowhere.Gone' can't be found");
    // An object before its class, whose superclass can't be found.
    let e = error(true, |b, _| {
        let object = b.export(0, 0, "Lost");
        b.set_data(object, object_data(Vec::new()));
        let orphan = b.export(0, 0, "Orphan");
        b.exports[object as usize - 1].class = orphan;
        let nowhere = b.package("Nowhere");
        let gone = b.import("Core", "Class", nowhere, "Gone");
        b.set_class(orphan, gone, 0, Vec::new());
    });
    assert_eq!(e, "the superclass of Class'Bad.Orphan' can't be found");
}

#[test]
fn values_that_cant_be_worked_out_are_errors() {
    // A class whose defaults are cut short.
    let cut = |b: &mut Builder, base: i32| {
        let cut = b.export(0, 0, "Cut");
        b.set_class(cut, base, 0, Vec::new());
        let mut data = b.data[cut as usize - 1].clone();
        data.pop();
        data.extend(common::index(b.name("Title")));
        b.set_data(cut, data);
        cut
    };
    let e = error(false, |b, base| {
        cut(b, base);
    });
    assert_eq!(e, "Class'Bad.Cut''s defaults can't be worked out");
    // An object of that class.
    let e = error(true, |b, base| {
        let cut = cut(b, base);
        // Not localized itself, so that only the object's class is looked at.
        b.set_flags(cut, PUBLIC | RF_NOT_FOR_CLIENT);
        let object = b.export(cut, 0, "Piece");
        b.set_data(object, object_data(Vec::new()));
    });
    assert_eq!(e, "Class'Bad.Cut''s defaults can't be worked out");
    // An object whose properties are cut short.
    let e = error(true, |b, base| {
        let object = b.export(base, 0, "Torn");
        let data = common::index(b.name("Title"));
        b.set_data(object, data);
    });
    assert_eq!(e, "Base'Bad.Torn''s properties can't be read");

    // A localized property whose type can't be read: a class's, and an
    // object's.
    let odd = |b: &mut Builder, base: i32| {
        let odd = b.export(0, 0, "Odd");
        let inner = b.property(odd, "Inner", PropertyKind::Int, 1, 0, 0);
        let fixed = PropertyKind::FixedArray {
            inner: ObjectRef::from_raw(inner),
            count: 2,
        };
        let prop = b.property(odd, "Fixed", fixed, 1, CPF_LOCALIZED, 0);
        b.set_class(odd, base, prop, Vec::new());
        odd
    };
    let e = error(false, |b, base| {
        odd(b, base);
    });
    assert_eq!(e, "Class'Bad.Odd': the value of Fixed can't be worked out");
    let e = error(true, |b, base| {
        let odd = odd(b, base);
        b.set_flags(odd, PUBLIC | RF_NOT_FOR_CLIENT);
        let object = b.export(odd, 0, "OddOne");
        b.set_data(object, object_data(Vec::new()));
    });
    assert_eq!(e, "Odd'Bad.OddOne': the value of Fixed can't be worked out");
}
