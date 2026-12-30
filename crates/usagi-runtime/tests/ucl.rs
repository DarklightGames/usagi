//! The game's cache records (`.ucl` files), as `ucc make` writes them.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use std::sync::Arc;

use common::builder::*;
use tempfile::TempDir;
use usagi_pkg::{Package, Packages, PropertyKind, SearchPath};
use usagi_runtime::ucl::{CacheRecord, UclFile, cache_records, is_default_package};
use usagi_runtime::{CompiledClasses, Defaults};

const CLASS_ABSTRACT: u32 = 0x1;
const CLASS_NO_CACHE_EXPORT: u32 = 0x0080_0000;

/// A string's value: its length with its NUL, its bytes and the NUL.
fn string(text: &str) -> Vec<u8> {
    [
        common::index(text.len() as i32 + 1),
        text.as_bytes().to_vec(),
        vec![0],
    ]
    .concat()
}

/// Tags that set these string properties.
fn strings(b: &mut Builder, values: &[(&str, &str)]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|(name, value)| b.simple(name, STR, &string(value)))
        .collect()
}

/// A tag that sets a bool, whose value is in the tag's array bit.
fn truth(b: &mut Builder, name: &str) -> Vec<u8> {
    [common::index(b.name(name)), vec![BOOL | 0x80 | 0x50, 0]].concat()
}

fn object() -> PropertyKind {
    PropertyKind::Object { class: ob(0) }
}

/// A class with these properties.
fn class(b: &mut Builder, name: &str, properties: Vec<(&str, PropertyKind)>) -> i32 {
    let class = b.export(0, 0, name);
    let mut next = 0;
    for (name, kind) in properties.into_iter().rev() {
        next = b.property(class, name, kind, 1, 0, next);
    }
    b.set_class(class, 0, next, Vec::new());
    class
}

/// A class with a dynamic array `array` of structs with these members.
fn class_of_structs(
    b: &mut Builder,
    name: &str,
    array: &str,
    members: Vec<(&str, PropertyKind)>,
) -> i32 {
    let class = b.export(0, 0, name);
    let struct_class = b.core_class("Struct");
    let structure = b.export(struct_class, class, "Item");
    let mut first = 0;
    for (name, kind) in members.into_iter().rev() {
        first = b.property(structure, name, kind, 1, 0, first);
    }
    let data = b.structure("Item", 0, first);
    let data = [vec![0], b.saved(data)].concat();
    b.set_data(structure, data);
    let inner = b.property(
        class,
        "Inner",
        PropertyKind::Struct {
            structure: ob(structure),
        },
        1,
        0,
        0,
    );
    let array = b.property(
        class,
        array,
        PropertyKind::Array { inner: ob(inner) },
        1,
        0,
        0,
    );
    b.set_class(class, 0, array, Vec::new());
    class
}

/// `Engine.u`: the classes whose subclasses are recorded, with the
/// properties their records have.
fn engine() -> Builder {
    let mut b = Builder::new();
    let all = |names: &[&'static str]| -> Vec<(&'static str, PropertyKind)> {
        names
            .iter()
            .map(|&name| (name, PropertyKind::Str))
            .collect()
    };
    class(
        &mut b,
        "Mutator",
        all(&[
            "ConfigMenuClassName",
            "GroupName",
            "IconMaterialName",
            "FriendlyName",
            "Description",
        ]),
    );
    let mut game = all(&[
        "Acronym",
        "MapPrefix",
        "ScreenShotName",
        "MapListType",
        "HUDSettingsMenu",
        "RulesMenuType",
        "GameName",
        "Description",
    ]);
    game.push(("bTeamGame", PropertyKind::Bool));
    class(&mut b, "GameInfo", game);
    let mut weapon = all(&["ItemName", "Description"]);
    weapon.push(("PickupClass", object()));
    weapon.push(("AttachmentClass", object()));
    class(&mut b, "Weapon", weapon);
    class(
        &mut b,
        "Vehicle",
        all(&["VehicleNameString", "VehicleDescription"]),
    );
    let mut announcer = all(&["SoundPackage", "FallbackSoundPackage", "AnnouncerName"]);
    announcer.push(("bEnglishOnly", PropertyKind::Bool));
    class(&mut b, "AnnouncerVoice", announcer);
    class_of_structs(
        &mut b,
        "CrosshairPack",
        "Crosshair",
        vec![
            ("FriendlyName", PropertyKind::Str),
            ("CrosshairTexture", object()),
        ],
    );
    b
}

/// The records of the package `add` builds, which can import classes from
/// `engine`.
fn records_with(
    engine: &Builder,
    add: impl FnOnce(&mut Builder),
) -> Result<Vec<CacheRecord>, String> {
    let dir = TempDir::new().unwrap();
    engine.write(dir.path(), "Engine.u");
    let mut b = Builder::new();
    add(&mut b);
    b.write(dir.path(), "Mine.u");
    let packages = Packages::new(vec![SearchPath::from_pattern(dir.path(), "*.u")]);
    let package = packages.add(Package::read(&dir.path().join("Mine.u")).unwrap());
    let classes = CompiledClasses::new(Arc::new(packages));
    cache_records(&Defaults::new(&classes), &package)
}

/// The records' text.
fn records(add: impl FnOnce(&mut Builder)) -> Vec<String> {
    let records = records_with(&engine(), add).unwrap();
    records.into_iter().map(|record| record.text).collect()
}

/// A class of the engine's.
fn engine_class(b: &mut Builder, name: &str) -> i32 {
    let engine = b.package("Engine");
    b.import("Core", "Class", engine, name)
}

#[test]
fn mutators() {
    let found = records_with(&engine(), |b| {
        let mutator = engine_class(b, "Mutator");
        let defaults = strings(
            b,
            &[
                ("ConfigMenuClassName", "Mine.Menu"),
                ("GroupName", "Group"),
                ("IconMaterialName", "Art.Icon"),
                ("FriendlyName", "Low \"Grav\""),
                ("Description", "Floaty"),
            ],
        );
        b.class("Full", mutator, 0, defaults);
        b.class("Bare", mutator, 0, Vec::new());
    })
    .unwrap();
    assert_eq!(
        found,
        [
            CacheRecord {
                kind: "Mutator",
                name: "Mine.Full".to_string(),
                text: "Mutator=(ClassName=Mine.Full,ConfigMenuClassName=Mine.Menu,\
                       GroupName=Group,IconMaterialName=Art.Icon,\
                       FriendlyName=Mine.Full.FriendlyName,Description=Mine.Full.Description,\
                       FriendlyName=Mine.Full.FriendlyName,\
                       FallbackName=\"Low \"Grav\"\",FallbackDesc=\"Floaty\")"
                    .to_string(),
            },
            CacheRecord {
                kind: "Mutator",
                name: "Mine.Bare".to_string(),
                text: "Mutator=(ClassName=Mine.Bare,\
                       FriendlyName=Mine.Bare.FriendlyName,Description=Mine.Bare.Description,\
                       FallbackName=\"Bare\",FallbackDesc=\"Bare\")"
                    .to_string(),
            },
        ]
    );
}

#[test]
fn games() {
    let found = records(|b| {
        let game = engine_class(b, "GameInfo");
        let mut defaults = strings(
            b,
            &[
                ("Acronym", "DM"),
                ("MapPrefix", "DM"),
                ("ScreenShotName", "Shots.DM"),
                ("MapListType", "Mine.Maps"),
                ("HUDSettingsMenu", "Mine.HUD"),
                ("RulesMenuType", "Mine.Rules"),
                ("GameName", "Deathmatch"),
            ],
        );
        defaults.extend(truth(b, "bTeamGame"));
        b.class("Full", game, 0, defaults);
        // An acronym that isn't one.
        let defaults = strings(b, &[("Acronym", "???")]);
        b.class("Bare", game, 0, defaults);
    });
    assert_eq!(
        found,
        [
            "Game=(ClassName=Mine.Full,GameName=Mine.Full.GameName,TeamGame=1,GameAcronym=DM,\
             MapPrefix=DM,Screenshot=Shots.DM,MapListClassName=Mine.Maps,HUDMenu=Mine.HUD,\
             RulesMenu=Mine.Rules,Description=Mine.Full.Description,\
             FallbackName=\"Deathmatch\",FallbackDesc=\"Deathmatch\")",
            "Game=(ClassName=Mine.Bare,GameName=Mine.Bare.GameName,TeamGame=0,\
             Description=Mine.Bare.Description,FallbackName=\"Bare\",FallbackDesc=\"Bare\")",
        ]
    );
}

#[test]
fn weapons() {
    let found = records(|b| {
        let weapon = engine_class(b, "Weapon");
        let pickup = b.class("Pickup", 0, 0, Vec::new());
        let attachment = b.class("Attachment", 0, 0, Vec::new());
        let mut defaults = strings(b, &[("ItemName", "Rifle"), ("Description", "Bang")]);
        defaults.extend(b.simple("PickupClass", OBJECT, &common::index(pickup)));
        defaults.extend(b.simple("AttachmentClass", OBJECT, &common::index(attachment)));
        let full = b.class("Full", weapon, 0, defaults);
        // It inherits what it doesn't set. Its own `ItemName` isn't the
        // weapon's.
        let kid = b.export(0, 0, "Kid");
        let own = b.property(kid, "ItemName", PropertyKind::Str, 1, 0, 0);
        let defaults = b.simple("PickupClass", OBJECT, &common::index(0));
        b.set_class(kid, full, own, defaults);
        b.class("Bare", weapon, 0, Vec::new());
    });
    assert_eq!(
        found,
        [
            "Weapon=(ClassName=Mine.Full,PickupClassName=Mine.Pickup,\
             AttachmentClassName=Mine.Attachment,FriendlyName=Mine.Full.ItemName,\
             Description=Mine.Full.Description,FallbackName=\"Rifle\",FallbackDesc=\"Bang\")",
            "Weapon=(ClassName=Mine.Kid,AttachmentClassName=Mine.Attachment,\
             FriendlyName=Mine.Kid.ItemName,Description=Mine.Kid.Description,\
             FallbackName=\"Rifle\",FallbackDesc=\"Bang\")",
            "Weapon=(ClassName=Mine.Bare,FallbackName=\"Bare\",FallbackDesc=\"Bare\")",
        ]
    );
}

#[test]
fn vehicles_and_announcers_fall_back_to_their_paths() {
    let found = records(|b| {
        let vehicle = engine_class(b, "Vehicle");
        let defaults = strings(
            b,
            &[("VehicleNameString", "Tank"), ("VehicleDescription", "Big")],
        );
        b.class("Tank", vehicle, 0, defaults);
        b.class("Car", vehicle, 0, Vec::new());
        let announcer = engine_class(b, "AnnouncerVoice");
        let mut defaults = strings(
            b,
            &[
                ("SoundPackage", "Voices"),
                ("FallbackSoundPackage", "Others"),
                ("AnnouncerName", "Loud"),
            ],
        );
        defaults.extend(truth(b, "bEnglishOnly"));
        b.class("Loud", announcer, 0, defaults);
        b.class("Quiet", announcer, 0, Vec::new());
    });
    assert_eq!(
        found,
        [
            "Vehicle=(ClassName=Mine.Tank,FriendlyName=Mine.Tank.VehicleNameString,\
             Description=Mine.Tank.VehicleDescription,\
             FallbackName=\"Tank\",FallbackDesc=\"Big\")",
            "Vehicle=(ClassName=Mine.Car,FallbackName=\"Mine.Car\",FallbackDesc=\"Mine.Car\")",
            "Announcer=(ClassName=Mine.Loud,PackageName=Voices,FallbackPackage=Others,\
             EnglishOnly=1,FriendlyName=Mine.Loud.AnnouncerName,FallbackName=\"Loud\")",
            "Announcer=(ClassName=Mine.Quiet,PackageName=,EnglishOnly=0,\
             FallbackName=\"Mine.Quiet\")",
        ]
    );
}

/// The value of a crosshair pack's `Crosshair`: each one's name and
/// texture.
fn crosshair_array(b: &mut Builder, crosshairs: &[(&str, i32)]) -> Vec<u8> {
    let mut value = common::index(crosshairs.len() as i32);
    for (name, texture) in crosshairs {
        value.extend(strings(b, &[("FriendlyName", name)]));
        value.extend(b.simple("CrosshairTexture", OBJECT, &common::index(*texture)));
        value.push(0);
    }
    b.simple("Crosshair", ARRAY, &value)
}

#[test]
fn each_crosshair_has_a_record() {
    let found = records_with(&engine(), |b| {
        let pack = engine_class(b, "CrosshairPack");
        let art = b.package("Art");
        let dot = b.import("Engine", "Texture", art, "Dot");
        let defaults = crosshair_array(b, &[("Dot (1)", dot), ("Nothing", 0)]);
        b.class("Pack", pack, 0, defaults);
        b.class("Empty", pack, 0, Vec::new());
    })
    .unwrap();
    let names: Vec<(&str, &str)> = found.iter().map(|r| (r.kind, &*r.name)).collect();
    assert_eq!(names, [("Crosshair", "Dot (1)"), ("Crosshair", "Nothing")]);
    assert_eq!(
        found[0].text,
        "Crosshair=(FriendlyName=\"Dot (1)\",CrosshairTexture=Art.Dot,ClassName=Mine.Pack)"
    );
    assert_eq!(
        found[1].text,
        "Crosshair=(FriendlyName=\"Nothing\",CrosshairTexture=None,ClassName=Mine.Pack)"
    );
}

#[test]
fn only_classes_the_game_can_use_are_recorded() {
    let found = records_with(&engine(), |b| {
        let mutator = engine_class(b, "Mutator");
        let base = b.export(0, 0, "Base");
        b.set_class_with_flags(base, mutator, 0, Vec::new(), CLASS_ABSTRACT);
        let exempt = b.export(0, 0, "Exempt");
        b.set_class_with_flags(exempt, base, 0, Vec::new(), CLASS_NO_CACHE_EXPORT);
        // Neither is inherited.
        b.class("Kid", exempt, 0, Vec::new());
        // A class of no kind that's recorded, a deleted class and an object
        // that isn't a class.
        b.class("Other", 0, 0, Vec::new());
        b.export(0, 0, "Deleted");
        let object = b.export(mutator, 0, "Placed");
        b.set_data(object, vec![0]);
    })
    .unwrap();
    let names: Vec<&str> = found.iter().map(|record| &*record.name).collect();
    assert_eq!(names, ["Mine.Kid"]);
    // `Engine.Mutator` itself isn't one either.
    let dir = TempDir::new().unwrap();
    engine().write(dir.path(), "Engine.u");
    let packages = Packages::new(vec![SearchPath::from_pattern(dir.path(), "*.u")]);
    let package = packages.add(Package::read(&dir.path().join("Engine.u")).unwrap());
    let classes = CompiledClasses::new(Arc::new(packages));
    let defaults = Defaults::new(&classes);
    assert_eq!(cache_records(&defaults, &package), Ok(Vec::new()));
}

#[test]
fn classes_that_cant_be_recorded_are_errors() {
    let error = |engine: &Builder, name: &str| {
        records_with(engine, |b| {
            let class = engine_class(b, name);
            b.class("Bad", class, 0, Vec::new());
        })
        .unwrap_err()
    };
    assert_eq!(
        error(&engine(), "Gone"),
        "the superclass of Class'Mine.Bad' can't be found"
    );
    // Defaults that are cut short.
    let e = records_with(&engine(), |b| {
        let mutator = engine_class(b, "Mutator");
        let bad = b.class("Bad", mutator, 0, Vec::new());
        let mut data = b.data[bad as usize - 1].clone();
        data.pop();
        data.extend(common::index(b.name("GroupName")));
        b.set_data(bad, data);
    })
    .unwrap_err();
    assert_eq!(e, "Class'Mine.Bad''s defaults can't be worked out");

    // Every property a record needs, missing from an engine whose classes
    // lack it (or have it as an int) and have the rest.
    let str = || PropertyKind::Str;
    let bool = || PropertyKind::Bool;
    let kinds: [(&str, Vec<(&str, PropertyKind)>); 5] = [
        (
            "Mutator",
            vec![
                ("ConfigMenuClassName", str()),
                ("GroupName", str()),
                ("IconMaterialName", str()),
                ("FriendlyName", str()),
                ("Description", str()),
            ],
        ),
        (
            "GameInfo",
            vec![
                ("Acronym", str()),
                ("bTeamGame", bool()),
                ("MapPrefix", str()),
                ("ScreenShotName", str()),
                ("MapListType", str()),
                ("HUDSettingsMenu", str()),
                ("RulesMenuType", str()),
                ("GameName", str()),
                ("Description", str()),
            ],
        ),
        (
            "Weapon",
            vec![
                ("PickupClass", object()),
                ("AttachmentClass", object()),
                ("ItemName", str()),
                ("Description", str()),
            ],
        ),
        (
            "Vehicle",
            vec![("VehicleNameString", str()), ("VehicleDescription", str())],
        ),
        (
            "AnnouncerVoice",
            vec![
                ("SoundPackage", str()),
                ("FallbackSoundPackage", str()),
                ("bEnglishOnly", bool()),
                ("AnnouncerName", str()),
            ],
        ),
    ];
    for (name, properties) in &kinds {
        for (missing, _) in properties {
            for as_int in [false, true] {
                let mut b = Builder::new();
                let properties = properties
                    .iter()
                    .filter(|(property, _)| as_int || property != missing)
                    .map(|(property, kind)| {
                        let int = property == missing;
                        (
                            *property,
                            if int { PropertyKind::Int } else { kind.clone() },
                        )
                    })
                    .collect();
                class(&mut b, name, properties);
                assert_eq!(
                    error(&b, name),
                    format!("Class'Mine.Bad': the value of {missing} can't be worked out")
                );
            }
        }
    }
}

#[test]
fn crosshairs_that_cant_be_read_are_errors() {
    let error = |members: Vec<(&str, PropertyKind)>| {
        let mut b = Builder::new();
        class_of_structs(&mut b, "CrosshairPack", "Crosshair", members);
        records_with(&b, |b| {
            let pack = engine_class(b, "CrosshairPack");
            // One crosshair, with nothing set.
            let defaults = b.simple("Crosshair", ARRAY, &[1, 0]);
            b.class("Pack", pack, 0, defaults);
        })
        .unwrap_err()
    };
    let expected = "Class'Mine.Pack': the value of Crosshair can't be worked out";
    assert_eq!(error(vec![("FriendlyName", PropertyKind::Str)]), expected);
    assert_eq!(error(vec![("CrosshairTexture", object())]), expected);
}

/// Whether each of `names` is one of the game's own packages, with this
/// `CacheManager` in `Engine.u`.
fn default_packages(add: impl FnOnce(&mut Builder), names: &[&str]) -> Vec<bool> {
    let dir = TempDir::new().unwrap();
    let mut b = Builder::new();
    add(&mut b);
    b.write(dir.path(), "Engine.u");
    let packages = Packages::new(vec![SearchPath::from_pattern(dir.path(), "*.u")]);
    let classes = CompiledClasses::new(Arc::new(packages));
    let defaults = Defaults::new(&classes);
    names
        .iter()
        .map(|name| is_default_package(&defaults, name))
        .collect()
}

#[test]
fn the_games_own_packages_are_those_its_cache_manager_lists() {
    /// `CacheManager`, whose `DefaultContent` has structs with `member`, an
    /// array of `kind`, and these elements.
    fn manager(b: &mut Builder, member: &str, kind: PropertyKind, elements: Vec<u8>) {
        let class = class_of_structs(b, "CacheManager", "DefaultContent", Vec::new());
        // The struct's member, whose inner property is declared in it.
        let structure = class + 1;
        let inner = b.property(structure, "Inner", kind, 1, 0, 0);
        let array = b.property(
            structure,
            member,
            PropertyKind::Array { inner: ob(inner) },
            1,
            0,
            0,
        );
        let data = b.structure("Item", 0, array);
        let data = [vec![0], b.saved(data)].concat();
        b.set_data(structure, data);
        let mut value = vec![1];
        value.extend(b.simple(member, ARRAY, &elements));
        value.push(0);
        let defaults = b.simple("DefaultContent", ARRAY, &value);
        // `DefaultContent` is the last property `class_of_structs` made.
        b.set_class(class, 0, inner - 1, defaults);
    }
    let paths = [
        vec![2],
        string("XGame.xDeathMatch"),
        string("UTV2004s.utvMutator"),
    ]
    .concat();
    let names = [
        "XGame",
        "xgame",
        "UTV",
        "XGameMore",
        "Mine",
        // Longer than any path.
        "XGame.xDeathMatch.AndSomeMore",
    ];
    let list = paths.clone();
    assert_eq!(
        default_packages(|b| manager(b, "Classes", PropertyKind::Str, list), &names),
        [true, true, true, false, false, false]
    );
    // Not what's in another member, or isn't a string.
    assert_eq!(
        default_packages(|b| manager(b, "Maps", PropertyKind::Str, paths), &["XGame"]),
        [false]
    );
    let int = [vec![1], ints(&[5])].concat();
    assert_eq!(
        default_packages(
            |b| manager(b, "Classes", PropertyKind::Int, int),
            &["XGame"]
        ),
        [false]
    );
    // No list, a list of something else, and no `CacheManager`.
    assert_eq!(
        default_packages(
            |b| {
                class(b, "CacheManager", Vec::new());
            },
            &["XGame"]
        ),
        [false]
    );
    assert_eq!(
        default_packages(
            |b| {
                class(
                    b,
                    "CacheManager",
                    vec![("DefaultContent", PropertyKind::Str)],
                );
            },
            &["XGame"]
        ),
        [false]
    );
    assert_eq!(
        default_packages(
            |b| {
                let class = b.export(0, 0, "CacheManager");
                let inner = b.property(class, "Inner", PropertyKind::Int, 1, 0, 0);
                let array = PropertyKind::Array { inner: ob(inner) };
                let array = b.property(class, "DefaultContent", array, 1, 0, 0);
                b.set_class(class, 0, array, Vec::new());
            },
            &["XGame"]
        ),
        [false]
    );
    assert_eq!(default_packages(|_| {}, &["XGame"]), [false]);
}

#[test]
fn files_are_updated_and_sorted() {
    let mut file = UclFile::read(
        "Weapon=(ClassName=M.W,Old=1)\r\n\r\nMutator=(ClassName=M.a,Old=1)\nOdd line\r\n",
    );
    // In place of the one for the same class, in any case.
    file.add("weapon=(classname=m.w,New=1)");
    file.add("Mutator=(ClassName=M.B,New=1)");
    // Not the same class: the comma counts.
    file.add("Weapon=(ClassName=M.Wx,New=1)");
    file.add("Weapon=(é");
    // A record of two lines is two, and an empty one none.
    file.add("Game=(ClassName=M.G,FallbackName=\"one\r\ntwo\")");
    file.add("");
    assert_eq!(
        file.write(),
        "Game=(ClassName=M.G,FallbackName=\"one\r\n\
         Mutator=(ClassName=M.B,New=1)\r\n\
         Mutator=(ClassName=M.a,Old=1)\r\n\
         Odd line\r\n\
         Weapon=(ClassName=M.Wx,New=1)\r\n\
         Weapon=(é\r\n\
         two\")\r\n\
         weapon=(classname=m.w,New=1)"
    );
    assert_eq!(UclFile::read(""), UclFile::default());
}
