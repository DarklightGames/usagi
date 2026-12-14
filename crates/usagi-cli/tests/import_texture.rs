//! `usagi pkg import-texture`.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use assert_cmd::Command;
use common::builder::*;
use predicates::prelude::*;
use tempfile::TempDir;
use usagi_io::{DdsWriter, Image, Level, TgaWriter, Writer};
use usagi_pkg::archive::NameRef;
use usagi_pkg::{
    Enum, Field, ObjectRef, Package, Packages, PropertyKind, SearchPath, TextureFormat, Value,
};

fn usagi(dir: &Path) -> Command {
    let mut command = Command::cargo_bin("usagi").unwrap();
    command.current_dir(dir).env_remove("NO_COLOR");
    command
}

/// An enum export `name` with these values, in `b`.
fn enumeration(b: &mut Builder, name: &str, values: &[&str]) -> i32 {
    let enum_class = b.core_class("Enum");
    let export = b.export(enum_class, 0, name);
    let names: Vec<_> = values.iter().map(|v| NameRef(b.name(v))).collect();
    let set = Enum {
        field: Field {
            super_field: ObjectRef::Null,
            next: ObjectRef::Null,
        },
        names,
    };
    let data = [vec![0], b.saved(set)].concat();
    b.set_data(export, data);
    export
}

const LOD_SETS: [&str; 8] = [
    "LODSET_None",
    "LODSET_World",
    "LODSET_PlayerSkin",
    "LODSET_WeaponSkin",
    "LODSET_Terrain",
    "LODSET_Interface",
    "LODSET_RenderMap",
    "LODSET_Lightmap",
];

const FORMATS: [&str; 12] = [
    "TEXF_P8",
    "TEXF_RGBA7",
    "TEXF_RGB16",
    "TEXF_DXT1",
    "TEXF_RGB8",
    "TEXF_RGBA8",
    "TEXF_NODATA",
    "TEXF_DXT3",
    "TEXF_DXT5",
    "TEXF_L8",
    "TEXF_G16",
    "TEXF_RRRGGGBBB",
];

/// A game: `System/Default.ini` with its `Paths`, `System/Engine.u` with the
/// class `Texture`, and `Textures/MyPkg.utx` with a group `Walls`.
fn game() -> TempDir {
    let dir = TempDir::new().unwrap();
    let system = dir.path().join("System");
    let textures = dir.path().join("Textures");
    fs::create_dir_all(&system).unwrap();
    fs::create_dir_all(&textures).unwrap();
    fs::write(
        system.join("Default.ini"),
        "[Core.System]\nPaths=../System/*.u\nPaths=../Textures/*.utx\n",
    )
    .unwrap();

    let mut b = Builder::new();
    let struct_class = b.core_class("Struct");
    let color = b.export(struct_class, 0, "Color");
    let mut next = 0;
    for name in ["A", "R", "G", "B"] {
        next = b.property(
            color,
            name,
            PropertyKind::Byte {
                enumeration: ObjectRef::Null,
            },
            1,
            0,
            next,
        );
    }
    let mut s = b.structure("Color", 0, next);
    s.field.next = ObjectRef::Null;
    let data = [vec![0], b.saved(s)].concat();
    b.set_data(color, data);
    let lod = enumeration(&mut b, "ELODSet", &LOD_SETS);
    let format = enumeration(&mut b, "ETextureFormat", &FORMATS);
    let texture = b.export(0, 0, "Texture");
    let byte = || PropertyKind::Byte {
        enumeration: ObjectRef::Null,
    };
    let mut next = 0;
    for (name, kind) in [
        ("bMasked", PropertyKind::Bool),
        ("bAlphaTexture", PropertyKind::Bool),
        (
            "MipZero",
            PropertyKind::Struct {
                structure: ob(color),
            },
        ),
        ("VClamp", PropertyKind::Int),
        ("UClamp", PropertyKind::Int),
        ("VSize", PropertyKind::Int),
        ("USize", PropertyKind::Int),
        ("VBits", byte()),
        ("UBits", byte()),
        (
            "LODSet",
            PropertyKind::Byte {
                enumeration: ob(lod),
            },
        ),
        (
            "Format",
            PropertyKind::Byte {
                enumeration: ob(format),
            },
        ),
    ] {
        next = b.property(texture, name, kind, 1, 0, next);
    }
    let mut defaults = b.simple("LODSet", 1, &[1]);
    defaults.extend(b.prop("MipZero", 10, Some("Color"), None, &[64, 128, 64, 0], 4));
    b.set_class(texture, 0, next, defaults);
    b.write(&system, "Engine.u");

    let mut b = Builder::new();
    let package = b.package("Core");
    let class = b.import("Core", "Class", package, "Package");
    let group = b.export(class, 0, "Walls");
    b.set_flags(group, 0x0007_0004);
    b.set_data(group, vec![0]);
    b.write(&textures, "MyPkg.utx");
    dir
}

fn rgba(width: usize, alpha: fn(usize) -> u8) -> Image {
    Image {
        format: TextureFormat::Rgba8,
        levels: vec![Level {
            width,
            height: width,
            data: (0..width * width)
                .flat_map(|i| [10, 20, 30, alpha(i)])
                .collect(),
        }],
        palette: Vec::new(),
    }
}

fn write(path: &Path, writer: &impl Writer<Image>, image: &Image) {
    let mut bytes = Vec::new();
    writer.write(image, &mut bytes).unwrap();
    fs::write(path, bytes).unwrap();
}

/// The tagged properties of an export of the package in `Textures`.
fn tags(dir: &Path, file: &Path, export: usize) -> Vec<(String, Value)> {
    let packages = Packages::new(vec![SearchPath::from_pattern(&dir.join("System"), "*.u")]);
    let mut package = Package::read(&dir.join(file)).unwrap();
    package.name = "MyPkg".to_string();
    let package = Arc::new(package);
    packages
        .properties(&package, export)
        .unwrap()
        .map(|p| {
            let p = p.unwrap();
            (p.name, p.value)
        })
        .collect()
}

fn flag(tags: &[(String, Value)], name: &str) -> bool {
    tags.iter()
        .any(|(n, v)| n == name && *v == Value::Bool(true))
}

#[test]
fn a_tga_is_added_in_place_with_the_transparency_its_alpha_has() {
    let dir = game();
    write(
        &dir.path().join("Brick.tga"),
        &TgaWriter,
        &rgba(4, |i| if i == 0 { 0 } else { 255 }),
    );
    usagi(dir.path())
        .args([
            "pkg",
            "import-texture",
            "Textures/MyPkg.utx",
            "Walls.Brick",
            "Brick.tga",
        ])
        .assert()
        .code(0)
        .stdout(format!(
            "Texture'MyPkg.Walls.Brick' added to {} (4×4 RGBA8, 3 mipmaps)\n",
            // The path as the command was given it, not rebuilt with this
            // platform's separator.
            "Textures/MyPkg.utx"
        ))
        .stderr("");
    let tags = tags(dir.path(), Path::new("Textures/MyPkg.utx"), 1);
    assert!(flag(&tags, "bMasked") && !flag(&tags, "bAlphaTexture"));
    assert!(tags.contains(&("Format".to_string(), Value::Byte(5))));

    // Again: it's there now.
    usagi(dir.path())
        .args([
            "pkg",
            "import-texture",
            "Textures/MyPkg.utx",
            "MyPkg.Walls.Brick",
            "Brick.tga",
        ])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("Walls.Brick is there already"));
}

#[test]
fn a_dds_is_added_to_another_file_as_it_is() {
    let dir = game();
    let image = Image {
        format: TextureFormat::Dxt1,
        levels: (0..3)
            .map(|i| Level {
                width: 8 >> i,
                height: 8 >> i,
                data: vec![i as u8 + 1; [32, 8, 8][i]],
            })
            .collect(),
        palette: Vec::new(),
    };
    write(&dir.path().join("Wall.DDS"), &DdsWriter, &image);
    let original = fs::read(dir.path().join("Textures/MyPkg.utx")).unwrap();
    usagi(dir.path())
        .args([
            "pkg",
            "import-texture",
            "Textures/MyPkg.utx",
            "Texture'MyPkg.Wall'",
            "Wall.DDS",
            "--transparency",
            "alpha",
            "--lod-set",
            "lodset_interface",
            "-o",
            "Out.utx",
        ])
        .assert()
        .code(0)
        .stdout("Texture'MyPkg.Wall' added to Out.utx (8×8 DXT1, 3 mipmaps)\n");
    // The original is as it was.
    assert_eq!(
        fs::read(dir.path().join("Textures/MyPkg.utx")).unwrap(),
        original
    );
    let tags = tags(dir.path(), Path::new("Out.utx"), 1);
    assert!(flag(&tags, "bAlphaTexture") && !flag(&tags, "bMasked"));
    assert!(tags.contains(&("LODSet".to_string(), Value::Byte(5))));
    assert!(tags.contains(&("Format".to_string(), Value::Byte(3))));
}

#[test]
fn what_cant_be_added_is_refused_with_the_reason() {
    let dir = game();
    write(
        &dir.path().join("Gray.tga"),
        &TgaWriter,
        &Image {
            format: TextureFormat::L8,
            levels: vec![Level {
                width: 2,
                height: 2,
                data: vec![0; 4],
            }],
            palette: Vec::new(),
        },
    );
    fs::write(dir.path().join("Pic.png"), b"").unwrap();
    let run = |args: &[&str]| {
        usagi(dir.path())
            .args(["pkg", "import-texture", "Textures/MyPkg.utx"])
            .args(args)
            .assert()
    };
    run(&["T", "Gray.tga"])
        .code(2)
        .stderr(predicate::str::contains("Gray.tga").and(predicate::str::contains("L8")));
    run(&["T", "Pic.png"])
        .code(2)
        .stderr(predicate::str::contains("has to be a .tga or .dds file"));
    run(&["T", "Missing.tga"])
        .code(2)
        .stderr(predicate::str::starts_with("usagi: Missing.tga: "));
    run(&["Sound'MyPkg.T'", "Gray.tga"])
        .code(2)
        .stderr(predicate::str::contains(
            "a texture is of class Texture, not Sound",
        ));
    usagi(dir.path())
        .args([
            "pkg",
            "import-texture",
            "Textures/Nope.utx",
            "T",
            "Gray.tga",
        ])
        .assert()
        .code(2);
    write(&dir.path().join("Ok.tga"), &TgaWriter, &rgba(2, |_| 255));
    usagi(dir.path())
        .args([
            "pkg",
            "import-texture",
            "Textures/MyPkg.utx",
            "T",
            "Ok.tga",
            "--lod-set",
            "9",
        ])
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "9 isn't a ELODSet: it's one of LODSET_None, LODSET_World",
        ));
}

fn summary(path: &Path) -> usagi_pkg::Summary {
    Package::read(path).unwrap().summary
}

#[test]
fn a_new_package_has_the_file_format_of_the_games_engine_and_takes_a_texture() {
    let dir = game();
    let engine = summary(&dir.path().join("System/Engine.u"));
    usagi(dir.path())
        .args(["pkg", "new", "Textures/Fresh.utx"])
        .assert()
        .code(0)
        .stdout(format!(
            "Created {} (version {}/{})\n",
            "Textures/Fresh.utx",
            engine.version(),
            engine.licensee_version()
        ))
        .stderr("");
    let fresh = summary(&dir.path().join("Textures/Fresh.utx"));
    assert_eq!(
        (fresh.tag, fresh.file_version),
        (engine.tag, engine.file_version)
    );
    assert_eq!(fresh.package_flags.0, 1);
    assert_ne!(fresh.guid, engine.guid);

    // A texture goes into it, and it's the package's.
    write(&dir.path().join("T.tga"), &TgaWriter, &rgba(2, |_| 255));
    usagi(dir.path())
        .args([
            "pkg",
            "import-texture",
            "Textures/Fresh.utx",
            "Walls.Brick",
            "T.tga",
        ])
        .assert()
        .code(0);
    let tags = tags(dir.path(), Path::new("Textures/Fresh.utx"), 1);
    assert!(tags.contains(&("Format".to_string(), Value::Byte(5))));

    // It isn't replaced unless that's asked for.
    usagi(dir.path())
        .args(["pkg", "new", "Textures/Fresh.utx"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "is there already (--force replaces it)",
        ));
    assert_eq!(
        Package::read(&dir.path().join("Textures/Fresh.utx"))
            .unwrap()
            .exports()
            .len(),
        2
    );
    usagi(dir.path())
        .args(["pkg", "new", "Textures/Fresh.utx", "--force"])
        .assert()
        .code(0);
    assert_eq!(
        Package::read(&dir.path().join("Textures/Fresh.utx"))
            .unwrap()
            .exports()
            .len(),
        0
    );
}

#[test]
fn a_new_packages_format_can_be_given_or_found_by_another_game() {
    let dir = game();
    let engine = summary(&dir.path().join("System/Engine.u"));
    let elsewhere = TempDir::new().unwrap();
    let new = |args: &[&str]| {
        usagi(elsewhere.path())
            .args(["pkg", "new"])
            .args(args)
            .assert()
    };
    // Outside any game, with all of it given (the tag in hexadecimal).
    new(&[
        "A.utx",
        "--tag",
        "0x9E2A83C1",
        "--version",
        "100",
        "--licensee",
        "7",
    ])
    .code(0)
    .stdout("Created A.utx (version 100/7)\n");
    let a = summary(&elsewhere.path().join("A.utx"));
    assert_eq!(
        (a.tag, a.version(), a.licensee_version()),
        (0x9E2A83C1, 100, 7)
    );
    // In decimal, and compressed.
    new(&[
        "B.utx.uz2",
        "--tag",
        "2653586369",
        "--version",
        "100",
        "--licensee",
        "7",
    ])
    .code(0);
    assert!(elsewhere.path().join("B.utx.uz2").exists());
    assert_eq!(
        Package::read(&elsewhere.path().join("B.utx.uz2"))
            .unwrap()
            .name,
        "B"
    );
    // The game's folder, and what isn't given is its Engine's.
    let game_dir = dir.path().to_str().unwrap();
    new(&["C.utx", "--game", game_dir, "--licensee", "3"]).code(0);
    let c = summary(&elsewhere.path().join("C.utx"));
    assert_eq!(
        (c.tag, c.version(), c.licensee_version()),
        (engine.tag, engine.version(), 3)
    );
}

#[test]
fn a_new_package_that_cant_be_made_is_refused_with_the_reason() {
    let dir = game();
    let elsewhere = TempDir::new().unwrap();
    let new = |dir: &Path, args: &[&str]| usagi(dir).args(["pkg", "new"]).args(args).assert();
    new(elsewhere.path(), &["A.utx"]).code(2).stderr(
        predicate::str::contains("no game's Engine package").and(predicate::str::contains("--tag")),
    );
    new(elsewhere.path(), &["A.utx", "--game", "."])
        .code(2)
        .stderr(predicate::str::contains("isn't in a game"));
    new(dir.path(), &[".utx"])
        .code(2)
        .stderr(predicate::str::contains("has no package name"));
    new(dir.path(), &["Textures/A.utx", "--tag", "12345"])
        .code(2)
        .stderr(predicate::str::starts_with("usagi: Textures/A.utx: "));
    new(dir.path(), &["Textures/A.utx", "--version", "50"])
        .code(2)
        .stderr(predicate::str::contains("heritage"));
    new(dir.path(), &["Textures/A.utx", "--tag", "zz"])
        .code(2)
        .stderr(predicate::str::contains("invalid"));
    // A folder that isn't there.
    new(dir.path(), &["Nowhere/A.utx"]).code(2);
}
