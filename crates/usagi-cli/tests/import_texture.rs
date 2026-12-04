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
use usagi_pkg::{ObjectRef, Package, Packages, PropertyKind, SearchPath, TextureFormat, Value};

fn usagi(dir: &Path) -> Command {
    let mut command = Command::cargo_bin("usagi").unwrap();
    command.current_dir(dir).env_remove("NO_COLOR");
    command
}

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
        ("LODSet", byte()),
        ("Format", byte()),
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
            Path::new("Textures").join("MyPkg.utx").display()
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
    usagi(dir.path())
        .args([
            "pkg",
            "import-texture",
            "Textures/MyPkg.utx",
            "T",
            "Gray.tga",
            "--lod-set",
            "9",
        ])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("expected a number from 0 to 7"));
}
