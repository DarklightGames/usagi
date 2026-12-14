//! Making textures from images and adding them to packages.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::Arc;

use common::builder::*;
use usagi_io::{
    DdsReader, DdsWriter, Image, ImportError, Level, Reader, TEXTURE_FLAGS, TextureOptions,
    Transparency, Unusable, Writer, import_texture, texture_from_image,
};
use usagi_pkg::archive::NameRef;
use usagi_pkg::{
    Color, Enum, Field, ObjectRef, Package, PackageEditor, Packages, PropertyKind, SearchPath,
    Texture, TextureFormat, Value,
};
use usagi_runtime::CompiledClasses;

fn rgba(width: usize, height: usize, pixel: impl Fn(usize) -> [u8; 4]) -> Image {
    Image {
        format: TextureFormat::Rgba8,
        levels: vec![Level {
            width,
            height,
            data: (0..width * height).flat_map(pixel).collect(),
        }],
        palette: Vec::new(),
    }
}

fn dxt(format: TextureFormat, width: usize, height: usize, mips: usize) -> Image {
    let bytes = |w: usize, h: usize| {
        let blocks = w.div_ceil(4) * h.div_ceil(4);
        blocks * if format == TextureFormat::Dxt1 { 8 } else { 16 }
    };
    Image {
        format,
        levels: (0..mips)
            .map(|i| {
                let (w, h) = ((width >> i).max(1), (height >> i).max(1));
                Level {
                    width: w,
                    height: h,
                    // Not any particular blocks: they have to come out as
                    // they went in.
                    data: (0..bytes(w, h)).map(|b| (b * 7 + i * 13) as u8).collect(),
                }
            })
            .collect(),
        palette: Vec::new(),
    }
}

#[test]
fn mipmaps_are_averages_of_2_by_2_down_to_1_by_1() {
    // Blue, green, red and alpha: 10, 11, 12, 13 in the first channel, and
    // so on, so each average has a fraction to be dropped.
    let image = rgba(2, 2, |i| {
        let n = i as u8;
        [10 + n, 20 + 2 * n, 30 + 4 * n, 255 - n]
    });
    let chain = image.with_mipmaps().unwrap();
    assert_eq!(chain.levels.len(), 2);
    assert_eq!(chain.levels[0], image.levels[0]);
    // 11.5, 23, 36, 253.5
    assert_eq!(chain.levels[1].data, [11, 23, 36, 253]);
    assert_eq!((chain.levels[1].width, chain.levels[1].height), (1, 1));

    // A side of 1 stays 1, and its pixels are their own neighbours.
    let wide = rgba(4, 1, |i| [i as u8 * 10, 0, 0, 255])
        .with_mipmaps()
        .unwrap();
    let sizes: Vec<_> = wide.levels.iter().map(|l| (l.width, l.height)).collect();
    assert_eq!(sizes, [(4, 1), (2, 1), (1, 1)]);
    // (0 + 10) / 2 and (20 + 30) / 2, then 15 and 25 averaged.
    assert_eq!(wide.levels[1].data, [5, 0, 0, 255, 25, 0, 0, 255]);
    assert_eq!(wide.levels[2].data, [15, 0, 0, 255]);

    // One mipmap is a chain of one.
    let single = rgba(1, 1, |_| [1, 2, 3, 4]).with_mipmaps().unwrap();
    assert_eq!(single.levels.len(), 1);
}

#[test]
fn mipmaps_are_made_of_uncompressed_images_with_power_of_two_sizes_only() {
    let compressed = dxt(TextureFormat::Dxt1, 8, 8, 1);
    assert!(matches!(
        compressed.with_mipmaps(),
        Err(Unusable::Unsupported(m)) if m.contains("only for RGBA8")
    ));
    let odd = rgba(3, 4, |_| [0; 4]);
    assert!(matches!(
        odd.with_mipmaps(),
        Err(Unusable::Unsupported(m)) if m.contains("power of two")
    ));
}

#[test]
fn mip_zero_is_a_quarter_of_the_average_as_the_engine_works_it_out() {
    // The engine divides the sum by the number of bytes, not pixels.
    let white = rgba(2, 2, |_| [255; 4]);
    let zero = white.mip_zero().unwrap();
    assert_eq!(
        zero,
        Color {
            r: 63,
            g: 63,
            b: 63,
            a: 63
        }
    );
    // Blue, green, red, alpha are stored in that order.
    let image = rgba(1, 1, |_| [255, 0, 0, 0]);
    assert_eq!(
        image.mip_zero().unwrap(),
        Color {
            r: 0,
            g: 0,
            b: 63,
            a: 0
        }
    );
    let image = rgba(2, 2, |_| [201, 101, 0, 255]);
    let zero = image.mip_zero().unwrap();
    assert_eq!((zero.r, zero.g, zero.b, zero.a), (0, 25, 50, 63));
    // A compressed image is decoded for it.
    assert!(dxt(TextureFormat::Dxt5, 4, 4, 1).mip_zero().is_ok());
    let gray = Image {
        format: TextureFormat::L8,
        levels: vec![Level {
            width: 1,
            height: 1,
            data: vec![0],
        }],
        palette: Vec::new(),
    };
    assert!(matches!(gray.mip_zero(), Err(Unusable::Unsupported(_))));
}

#[test]
fn a_texture_is_made_of_an_image_as_it_is() {
    let image = rgba(4, 2, |i| [i as u8, 0, 0, 255]).with_mipmaps().unwrap();
    let new = texture_from_image(&image).unwrap();
    assert_eq!(new.spec.format, TextureFormat::Rgba8);
    assert_eq!((new.spec.u_size, new.spec.v_size), (4, 2));
    assert_eq!((new.spec.u_bits, new.spec.v_bits), (2, 1));
    assert_eq!((new.spec.u_clamp, new.spec.v_clamp), (4, 2));
    assert_eq!(new.texture.mips.len(), 3);
    assert_eq!(new.texture.mips[1].u_size, 2);
    assert_eq!(new.texture.mips[1].data.items, image.levels[1].data);

    for format in [
        TextureFormat::Dxt1,
        TextureFormat::Dxt3,
        TextureFormat::Dxt5,
    ] {
        let image = dxt(format, 8, 8, 4);
        let new = texture_from_image(&image).unwrap();
        for (mip, level) in new.texture.mips.iter().zip(&image.levels) {
            assert_eq!(mip.data.items, level.data);
        }
    }
}

#[test]
fn an_image_that_cant_be_a_texture_is_refused() {
    let gray = Image {
        format: TextureFormat::L8,
        levels: vec![Level {
            width: 1,
            height: 1,
            data: vec![0],
        }],
        palette: Vec::new(),
    };
    assert!(matches!(
        texture_from_image(&gray),
        Err(Unusable::Unsupported(_))
    ));
    // Not a power of two.
    let odd = rgba(3, 3, |_| [0; 4]);
    assert!(matches!(
        texture_from_image(&odd),
        Err(Unusable::Malformed(m)) if m.contains("power of two")
    ));
    // A mipmap that isn't half the one before.
    let mut skewed = rgba(4, 4, |_| [0; 4]).with_mipmaps().unwrap();
    skewed.levels.remove(1);
    assert!(matches!(
        texture_from_image(&skewed),
        Err(Unusable::Malformed(m)) if m.contains("mipmap 1")
    ));
}

/// A DDS file of an image, as UnrealEd exports one.
fn dds(image: &Image) -> Vec<u8> {
    let mut out = Vec::new();
    DdsWriter.write(image, &mut out).unwrap();
    out
}

#[test]
fn a_dds_file_is_read_as_it_is() {
    for format in [
        TextureFormat::Dxt1,
        TextureFormat::Dxt3,
        TextureFormat::Dxt5,
    ] {
        for (width, height, mips) in [(16, 8, 5), (4, 4, 1), (1, 1, 1), (2, 2, 2), (8, 2, 4)] {
            let image = dxt(format, width, height, mips);
            let read = DdsReader.read(&dds(&image)).unwrap();
            assert_eq!(read, image, "{:?} {}×{}", format, width, height);
        }
    }
    assert_eq!(DdsReader.extension(), "dds");
}

#[test]
fn what_a_dds_reader_would_misread_is_refused() {
    let good = dds(&dxt(TextureFormat::Dxt1, 8, 8, 4));
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (b"not a dds".to_vec(), "isn't a DDS"),
        (good[..100].to_vec(), "isn't a DDS"),
        (
            {
                let mut f = good.clone();
                f[8..12].copy_from_slice(&0x1007u32.to_le_bytes());
                f
            },
            "LINEARSIZE",
        ),
        (
            {
                let mut f = good.clone();
                f[84..88].copy_from_slice(b"DXT2");
                f
            },
            "isn't DXT1",
        ),
        (
            {
                let mut f = good.clone();
                f[112..116].copy_from_slice(&0x200u32.to_le_bytes());
                f
            },
            "cubemap",
        ),
        (
            {
                let mut f = good.clone();
                f[112..116].copy_from_slice(&0x200000u32.to_le_bytes());
                f
            },
            "volume",
        ),
        (
            {
                let mut f = good.clone();
                f[12..16].copy_from_slice(&0u32.to_le_bytes());
                f
            },
            "0",
        ),
        (
            {
                let mut f = good.clone();
                f[28..32].copy_from_slice(&5u32.to_le_bytes());
                f
            },
            "5 mipmaps",
        ),
        (good[..good.len() - 1].to_vec(), "ends in mipmap 3"),
    ];
    for (file, expected) in cases {
        match DdsReader.read(&file) {
            Err(Unusable::Unsupported(m) | Unusable::Malformed(m)) => {
                assert!(m.contains(expected), "{} in {}", expected, m)
            }
            other => panic!("{}: {:?}", expected, other),
        }
    }
    // No mipmap count is one mipmap, and anything after it is ignored.
    let mut one = dds(&dxt(TextureFormat::Dxt3, 8, 8, 1));
    one[28..32].copy_from_slice(&0u32.to_le_bytes());
    one.extend([1, 2, 3]);
    assert_eq!(DdsReader.read(&one).unwrap().levels.len(), 1);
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

/// The properties of `Engine.Texture`, in order, with the one a `Color` is
/// declared as.
fn texture_properties(
    color: i32,
    lod: i32,
    format: i32,
    clamp: i32,
) -> Vec<(&'static str, PropertyKind)> {
    let byte = || PropertyKind::Byte {
        enumeration: ObjectRef::Null,
    };
    let clamp = || PropertyKind::Byte {
        enumeration: ob(clamp),
    };
    vec![
        (
            "Palette",
            PropertyKind::Object {
                class: ObjectRef::Null,
            },
        ),
        (
            "Format",
            PropertyKind::Byte {
                enumeration: ob(format),
            },
        ),
        (
            "LODSet",
            PropertyKind::Byte {
                enumeration: ob(lod),
            },
        ),
        ("UBits", byte()),
        ("VBits", byte()),
        ("USize", PropertyKind::Int),
        ("VSize", PropertyKind::Int),
        ("UClamp", PropertyKind::Int),
        ("VClamp", PropertyKind::Int),
        (
            "MipZero",
            PropertyKind::Struct {
                structure: ob(color),
            },
        ),
        ("bAlphaTexture", PropertyKind::Bool),
        ("bMasked", PropertyKind::Bool),
        (
            "MaxColor",
            PropertyKind::Struct {
                structure: ob(color),
            },
        ),
        ("NormalLOD", PropertyKind::Int),
        ("UClampMode", clamp()),
        ("VClampMode", clamp()),
    ]
}

/// `Engine.u`, with the class `Texture`, a `Color` with these members
/// (`A`, `R`, `G`, `B`), and the properties `change` makes of the usual
/// ones given the `Color`; and `MyPkg.u`, a package with a group.
fn engine(
    dir: &Path,
    members: &[&str],
    change: impl Fn(Vec<(&'static str, PropertyKind)>, i32) -> Vec<(&'static str, PropertyKind)>,
) {
    let mut b = Builder::new();
    let struct_class = b.core_class("Struct");
    // A first member that starts with `=` renames the struct.
    let (struct_name, members) = match members.first() {
        Some(first) if first.starts_with('=') => (&first[1..], &members[1..]),
        _ => ("Color", members),
    };
    let color = b.export(struct_class, 0, struct_name);
    let mut next = 0;
    for name in members {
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
    let mut s = b.structure(struct_name, 0, next);
    s.field.next = ObjectRef::Null;
    let data = [vec![0], b.saved(s)].concat();
    b.set_data(color, data);

    let lod = enumeration(&mut b, "ELODSet", &LOD_SETS);
    let format = enumeration(&mut b, "ETextureFormat", &FORMATS);
    let clamp = enumeration(&mut b, "ETexClampMode", &["TC_Wrap", "TC_Clamp"]);
    let texture = b.export(0, 0, "Texture");
    let mut next = 0;
    // In reverse: the last one made is the first of the chain.
    for (name, kind) in change(texture_properties(color, lod, format, clamp), color)
        .into_iter()
        .rev()
    {
        next = b.property(texture, name, kind, 1, 0, next);
    }
    // Defaults: `LODSet=1`, and `MipZero=(64,128,64,0)` where it's a colour.
    let mut defaults = b.simple("LODSet", 1, &[1]);
    if struct_name == "Color" && !members.is_empty() {
        defaults.extend(b.prop("MipZero", 10, Some(struct_name), None, &[64, 128, 64, 0], 4));
    }
    b.set_class(texture, 0, next, defaults);
    b.write(dir, "Engine.u");

    let mut b = Builder::new();
    let package = b.package("Core");
    let class = b.import("Core", "Class", package, "Package");
    let group = b.export(class, 0, "Walls");
    b.set_flags(group, 0x0007_0004);
    b.set_data(group, vec![0]);
    b.write(dir, "MyPkg.u");
}

fn game(dir: &Path) {
    engine(dir, &["A", "R", "G", "B"], |properties, _| properties);
}

struct World {
    // Kept so the files are there as long as the classes are.
    _dir: tempfile::TempDir,
    classes: CompiledClasses,
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    game(dir.path());
    let packages = Packages::new(vec![SearchPath::from_pattern(dir.path(), "*.u")]);
    World {
        classes: CompiledClasses::new(Arc::new(packages)),
        _dir: dir,
    }
}

impl World {
    fn editor(&self) -> PackageEditor {
        PackageEditor::new(self.classes.packages().get("MyPkg").unwrap())
    }

    /// The package written and read back, as `MyPkg`.
    fn written(&self, editor: &PackageEditor) -> Arc<Package> {
        let bytes = editor.to_bytes(self.classes.packages()).unwrap();
        let mut package = Package::from_bytes(&bytes).unwrap();
        package.name = "MyPkg".to_string();
        Arc::new(package)
    }

    /// An export's tagged properties and mipmaps.
    fn texture(&self, package: &Arc<Package>, export: usize) -> (Vec<(String, Value)>, Texture) {
        let mut properties = self.classes.packages().properties(package, export).unwrap();
        let tags: Vec<_> = properties
            .by_ref()
            .map(|p| {
                let p = p.unwrap();
                (p.name, p.value)
            })
            .collect();
        let texture = package.read_native(export, properties.offset()).unwrap().0;
        (tags, texture)
    }
}

fn tag<'a>(tags: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    tags.iter().find(|(n, _)| n == name).map(|(_, v)| v)
}

#[test]
fn a_texture_is_added_to_a_package_with_what_differs_from_the_defaults() {
    let world = world();
    let mut editor = world.editor();
    let image = rgba(4, 4, |i| [i as u8 * 16, 100, 200, 255]);
    let export = import_texture(
        &mut editor,
        &world.classes,
        "Walls.Brick",
        image.clone(),
        true,
        TextureOptions::default(),
    )
    .unwrap();
    // The group was there, so only the texture was added.
    assert_eq!(export, ObjectRef::Export(1));
    assert_eq!(editor.exports().len(), 2);
    let package = world.written(&editor);
    let (tags, texture) = world.texture(&package, 1);

    let names: Vec<_> = tags.iter().map(|(n, _)| n.as_str()).collect();
    // `LODSet` is its default, and `bAlphaTexture` is false: not saved.
    assert_eq!(
        names,
        [
            "Format", "UBits", "VBits", "USize", "VSize", "UClamp", "VClamp", "MipZero"
        ]
    );
    assert_eq!(tag(&tags, "Format"), Some(&Value::Byte(5)));
    assert_eq!(tag(&tags, "USize"), Some(&Value::Int(4)));
    assert_eq!(tag(&tags, "UBits"), Some(&Value::Byte(2)));
    assert_eq!(tag(&tags, "UClamp"), Some(&Value::Int(4)));
    let zero = image.mip_zero().unwrap();
    assert_eq!(
        tag(&tags, "MipZero"),
        Some(&Value::Color {
            r: zero.r,
            g: zero.g,
            b: zero.b,
            a: zero.a
        })
    );

    // A chain of 3, the first as it was, and it's what the engine accepts.
    assert_eq!(texture.mips.len(), 3);
    assert_eq!(texture.mips[0].data.items, image.levels[0].data);
    let spec = usagi_pkg::TextureSpec {
        format: TextureFormat::Rgba8,
        u_size: 4,
        v_size: 4,
        u_bits: 2,
        v_bits: 2,
        u_clamp: 4,
        v_clamp: 4,
        has_palette: false,
    };
    assert!(texture.problems(&spec).is_empty());

    // The export: class `Engine.Texture`, in the group, with a texture's flags.
    let written = &package.exports()[1];
    assert_eq!(
        package.full_path(written.class).as_deref(),
        Some("Engine.Texture")
    );
    assert_eq!(written.outer, ObjectRef::Export(0));
    assert_eq!(written.flags, TEXTURE_FLAGS);
    // Its mipmaps' offsets are where its data is: it reads back and writes
    // the same.
    let again = world.editor();
    drop(again);
    let mut second = PackageEditor::new(Arc::clone(&package));
    second.keep_guid();
    let bytes = second.to_bytes(world.classes.packages()).unwrap();
    let rewritten = Package::from_bytes(&bytes).unwrap();
    assert_eq!(rewritten.export_data(1), package.export_data(1));
}

#[test]
fn compressed_blocks_are_written_as_they_were_read() {
    let world = world();
    for format in [
        TextureFormat::Dxt1,
        TextureFormat::Dxt3,
        TextureFormat::Dxt5,
    ] {
        let mut editor = world.editor();
        let image = DdsReader.read(&dds(&dxt(format, 16, 8, 5))).unwrap();
        import_texture(
            &mut editor,
            &world.classes,
            "Brick",
            image.clone(),
            false,
            TextureOptions::default(),
        )
        .unwrap();
        let package = world.written(&editor);
        let (tags, texture) = world.texture(&package, 1);
        let byte = match format {
            TextureFormat::Dxt1 => 3,
            TextureFormat::Dxt3 => 7,
            _ => 8,
        };
        assert_eq!(tag(&tags, "Format"), Some(&Value::Byte(byte)));
        for (mip, level) in texture.mips.iter().zip(&image.levels) {
            assert_eq!(mip.data.items, level.data, "{:?}", format);
        }
        assert_eq!(texture.mips.len(), 5);
        // A texture in the package itself, which has no group.
        assert_eq!(package.exports()[1].outer, ObjectRef::Null);
    }
}

#[test]
fn options_and_groups() {
    let world = world();
    let mut editor = world.editor();
    let image = rgba(2, 2, |_| [1, 2, 3, 4]);
    import_texture(
        &mut editor,
        &world.classes,
        "New.Deeper.Thing",
        image,
        false,
        TextureOptions {
            transparency: Some(Transparency::Masked),
            lod_set: Some("lodset_terrain".to_string()),
        },
    )
    .unwrap();
    let package = world.written(&editor);
    // `Walls` was there; `New` and `Deeper` and the texture are new.
    assert_eq!(package.exports().len(), 4);
    assert_eq!(
        package.full_path(ObjectRef::Export(3)).as_deref(),
        Some("MyPkg.New.Deeper.Thing")
    );
    let (tags, _) = world.texture(&package, 3);
    assert_eq!(tag(&tags, "bMasked"), Some(&Value::Bool(true)));
    assert_eq!(tag(&tags, "bAlphaTexture"), None);
    assert_eq!(tag(&tags, "LODSet"), Some(&Value::Byte(4)));
}

#[test]
fn what_cant_be_added_is_refused_with_why() {
    let world = world();
    let image = || rgba(2, 2, |_| [0; 4]);
    let add = |editor: &mut PackageEditor, path: &str, image: Image, mipmaps: bool| {
        import_texture(
            editor,
            &world.classes,
            path,
            image,
            mipmaps,
            TextureOptions::default(),
        )
    };

    let mut editor = world.editor();
    add(&mut editor, "Walls.Brick", image(), false).unwrap();
    // The same name again, a path with no name, and a group that's a texture.
    assert!(matches!(
        add(&mut editor, "Walls.Brick", image(), false),
        Err(ImportError::Package(e)) if e.to_string().contains("is there already")
    ));
    assert!(matches!(
        add(&mut editor, "Walls.", image(), false),
        Err(ImportError::Package(e)) if e.to_string().contains("has no name")
    ));
    assert!(matches!(
        add(&mut editor, "Walls.Brick.Inside", image(), false),
        Err(ImportError::Package(e)) if e.to_string().contains("isn't a group")
    ));
    // An image that can't be one, and mipmaps that can't be made.
    assert!(matches!(
        add(&mut editor, "Odd", rgba(3, 3, |_| [0; 4]), false),
        Err(ImportError::Image(Unusable::Malformed(_)))
    ));
    assert!(matches!(
        add(
            &mut editor,
            "Packed",
            dxt(TextureFormat::Dxt1, 8, 8, 1),
            true
        ),
        Err(ImportError::Image(Unusable::Unsupported(_)))
    ));
    let message = add(&mut editor, "Walls.Brick", image(), false)
        .unwrap_err()
        .to_string();
    assert!(message.contains("is there already"), "{}", message);
    let message = add(&mut editor, "Odd", rgba(3, 3, |_| [0; 4]), false)
        .unwrap_err()
        .to_string();
    assert!(message.contains("can't make a texture"), "{}", message);

    // No game: no `Engine.Texture`.
    let empty = tempfile::tempdir().unwrap();
    let bare = CompiledClasses::new(Arc::new(Packages::new(vec![SearchPath::from_pattern(
        empty.path(),
        "*.u",
    )])));
    let mut editor = world.editor();
    let error = import_texture(
        &mut editor,
        &bare,
        "T",
        image(),
        false,
        TextureOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(&error, ImportError::Game(m) if m.contains("isn't in the game's packages")));
    assert_eq!(
        error.to_string(),
        "Engine.Texture isn't in the game's packages"
    );
}

/// A game whose `Engine.Texture` isn't the engine's, and the import of a
/// texture into it, which says why it can't be.
fn refused_by(
    members: &[&str],
    change: impl Fn(Vec<(&'static str, PropertyKind)>, i32) -> Vec<(&'static str, PropertyKind)>,
) -> String {
    let dir = tempfile::tempdir().unwrap();
    engine(dir.path(), members, change);
    let classes = CompiledClasses::new(Arc::new(Packages::new(vec![SearchPath::from_pattern(
        dir.path(),
        "*.u",
    )])));
    let mut editor = PackageEditor::new(classes.packages().get("MyPkg").unwrap());
    let error = import_texture(
        &mut editor,
        &classes,
        "T",
        rgba(2, 2, |_| [255; 4]),
        false,
        TextureOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(error, ImportError::Game(_)), "{}", error);
    error.to_string()
}

#[test]
fn a_game_whose_texture_isnt_the_engines_is_refused() {
    // No `LODSet`, or one that isn't an enum, when it's asked for.
    let lod = |change: fn(&mut Vec<(&'static str, PropertyKind)>)| {
        let dir = tempfile::tempdir().unwrap();
        engine(dir.path(), &["A", "R", "G", "B"], |mut p, _| {
            change(&mut p);
            p
        });
        let classes =
            CompiledClasses::new(Arc::new(Packages::new(vec![SearchPath::from_pattern(
                dir.path(),
                "*.u",
            )])));
        let mut editor = PackageEditor::new(classes.packages().get("MyPkg").unwrap());
        let options = TextureOptions {
            lod_set: Some("World".to_string()),
            ..TextureOptions::default()
        };
        import_texture(
            &mut editor,
            &classes,
            "T",
            rgba(2, 2, |_| [0; 4]),
            false,
            options,
        )
        .unwrap_err()
        .to_string()
    };
    assert_eq!(
        lod(|p| p.retain(|(name, _)| *name != "LODSet")),
        "Engine.Texture has no property LODSet"
    );
    assert_eq!(
        lod(|p| {
            p.iter_mut().find(|(name, _)| *name == "LODSet").unwrap().1 = PropertyKind::Int
        }),
        "Engine.Texture's LODSet isn't an enum"
    );
    // A `Format` that's missing, isn't an enum, or is another enum, which has
    // no value for the format's name.
    let other_enum = |p: &mut Vec<(&'static str, PropertyKind)>| {
        let lod = p
            .iter()
            .find(|(name, _)| *name == "LODSet")
            .unwrap()
            .1
            .clone();
        p.iter_mut().find(|(name, _)| *name == "Format").unwrap().1 = lod;
    };
    for (change, message) in [
        (
            (|p: &mut Vec<(&'static str, PropertyKind)>| p.retain(|(n, _)| *n != "Format"))
                as fn(&mut Vec<(&'static str, PropertyKind)>),
            "Engine.Texture has no property Format",
        ),
        (
            |p| p.iter_mut().find(|(n, _)| *n == "Format").unwrap().1 = PropertyKind::Int,
            "Engine.Texture's Format isn't an enum",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        engine(dir.path(), &["A", "R", "G", "B"], |mut p, _| {
            change(&mut p);
            p
        });
        let classes =
            CompiledClasses::new(Arc::new(Packages::new(vec![SearchPath::from_pattern(
                dir.path(),
                "*.u",
            )])));
        let mut editor = PackageEditor::new(classes.packages().get("MyPkg").unwrap());
        let error = import_texture(
            &mut editor,
            &classes,
            "T",
            rgba(2, 2, |_| [0; 4]),
            false,
            TextureOptions::default(),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), message);
    }
    let dir = tempfile::tempdir().unwrap();
    engine(dir.path(), &["A", "R", "G", "B"], |mut p, _| {
        other_enum(&mut p);
        p
    });
    let classes = CompiledClasses::new(Arc::new(Packages::new(vec![SearchPath::from_pattern(
        dir.path(),
        "*.u",
    )])));
    let mut editor = PackageEditor::new(classes.packages().get("MyPkg").unwrap());
    let error = import_texture(
        &mut editor,
        &classes,
        "T",
        rgba(2, 2, |_| [0; 4]),
        false,
        TextureOptions::default(),
    )
    .unwrap_err();
    assert!(
        matches!(&error, ImportError::Invalid(m) if m.starts_with("TEXF_RGBA8 isn't a ELODSet")),
        "{}",
        error
    );
    // No `USize`.
    let message = refused_by(&["A", "R", "G", "B"], |mut p, _| {
        p.retain(|(name, _)| *name != "USize");
        p
    });
    assert_eq!(message, "Engine.Texture has no property USize");
    // `MipZero` isn't there, isn't a struct, or is one without colours' members.
    let message = refused_by(&["A", "R", "G", "B"], |mut p, _| {
        p.retain(|(name, _)| *name != "MipZero");
        p
    });
    assert!(message.contains("MipZero isn't a Color"), "{}", message);
    let message = refused_by(&["A", "R", "G", "B"], |mut p, _| {
        p.iter_mut().find(|(name, _)| *name == "MipZero").unwrap().1 = PropertyKind::Int;
        p
    });
    assert!(message.contains("MipZero isn't a Color"), "{}", message);
    let message = refused_by(&["A", "R"], |p, _| p);
    assert!(message.contains("MipZero isn't a Color"), "{}", message);
    // A struct that isn't a `Color` has no tag to be saved as.
    let message = refused_by(&["=Pixel", "A", "R", "G", "B"], |p, _| p);
    assert_eq!(message, "MipZero's struct isn't written as a tag");
    // A superclass that can't be found: the defaults can't be worked out.
    let dir = tempfile::tempdir().unwrap();
    engine(dir.path(), &["A", "R", "G", "B"], |p, _| p);
    let mut b = Builder::new();
    let nowhere = b.package("Nowhere");
    let lost = b.import("Core", "Class", nowhere, "Lost");
    let texture = b.export(0, 0, "Texture");
    b.set_class(texture, lost, 0, Vec::new());
    b.write(dir.path(), "Engine.u");
    let classes = CompiledClasses::new(Arc::new(Packages::new(vec![SearchPath::from_pattern(
        dir.path(),
        "*.u",
    )])));
    let mut editor = PackageEditor::new(classes.packages().get("MyPkg").unwrap());
    let error = import_texture(
        &mut editor,
        &classes,
        "T",
        rgba(2, 2, |_| [0; 4]),
        false,
        TextureOptions::default(),
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("defaults can't be worked out"),
        "{}",
        error
    );
}

/// Darkest Hour's own RGBA8 textures, made again from their first mipmap:
/// `MipZero` and every byte of the chain have to come out exactly (see
/// [`Image::with_mipmaps`]).
///
/// `USAGI_PKG_CORPUS` is a folder of `.utx` packages, and
/// `USAGI_PKG_CLASSES` the game's `System` folders (as in `usagi-pkg`'s
/// corpus test).
#[test]
#[ignore = "needs a game's packages"]
fn corpus_mipmaps_and_mip_zero_are_the_engines() {
    let (Ok(folder), Ok(system)) = (
        std::env::var("USAGI_PKG_CORPUS"),
        std::env::var("USAGI_PKG_CLASSES"),
    ) else {
        panic!("set USAGI_PKG_CORPUS and USAGI_PKG_CLASSES");
    };
    let paths = system
        .split(':')
        .map(|dir| SearchPath::from_pattern(Path::new(dir), "*.u"))
        .collect();
    let packages = Packages::new(paths);
    let (mut bytes, mut different, mut textures) = (0usize, 0usize, 0usize);
    for entry in walk(Path::new(&folder)) {
        if entry.extension().is_none_or(|e| e != "utx") {
            continue;
        }
        let package = Arc::new(Package::read(&entry).unwrap());
        for i in 0..package.exports().len() {
            if package.full_path(package.exports()[i].class).as_deref() != Some("Engine.Texture") {
                continue;
            }
            let mut properties = packages.properties(&package, i).unwrap();
            let mut stored = None;
            let mut rgba8 = false;
            for p in properties.by_ref() {
                let p = p.unwrap();
                match (p.name.as_str(), p.value) {
                    ("Format", Value::Byte(5)) => rgba8 = true,
                    ("MipZero", Value::Color { r, g, b, a }) => stored = Some((r, g, b, a)),
                    _ => {}
                }
            }
            if !rgba8 {
                continue;
            }
            let texture: Texture = package.read_native(i, properties.offset()).unwrap().0;
            let Ok(image) = Image::from_texture(&texture, TextureFormat::Rgba8, None, false) else {
                continue;
            };
            textures += 1;
            let zero = image.mip_zero().unwrap();
            assert_eq!(
                stored,
                Some((zero.r, zero.g, zero.b, zero.a)),
                "export {}",
                i
            );
            let first = Image {
                levels: vec![image.levels[0].clone()],
                ..image.clone()
            };
            if image.levels.len() > 1 && first.levels[0].width.is_power_of_two() {
                let made = first.with_mipmaps().unwrap();
                for (stored, made) in image.levels.iter().zip(&made.levels).skip(1) {
                    bytes += stored.data.len();
                    different += stored
                        .data
                        .iter()
                        .zip(&made.data)
                        .filter(|(a, b)| a != b)
                        .count();
                }
            }
        }
    }
    eprintln!("{textures} textures, {different} of {bytes} mipmap bytes differ");
    assert!(textures > 0 && different == 0);
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

#[test]
fn transparency_is_what_the_alpha_says() {
    let alpha = |f: fn(usize) -> u8| rgba(2, 2, move |i| [9, 9, 9, f(i)]).transparency();
    assert_eq!(alpha(|_| 255), Transparency::None);
    assert_eq!(
        alpha(|i| if i == 1 { 0 } else { 255 }),
        Transparency::Masked
    );
    assert_eq!(alpha(|_| 0), Transparency::Masked);
    assert_eq!(
        alpha(|i| if i == 1 { 128 } else { 255 }),
        Transparency::Alpha
    );
    // Compressed: DXT1 blocks of opaque colours, and of transparent black.
    let opaque = Image {
        format: TextureFormat::Dxt1,
        levels: vec![Level {
            width: 4,
            height: 4,
            data: vec![0, 0, 0, 0, 0, 0, 0, 0],
        }],
        palette: Vec::new(),
    };
    assert_eq!(opaque.transparency(), Transparency::None);
    let clear = Image {
        levels: vec![Level {
            width: 4,
            height: 4,
            data: vec![0, 0, 0, 0, 255, 255, 255, 255],
        }],
        ..opaque.clone()
    };
    assert_eq!(clear.transparency(), Transparency::Masked);
    // No alpha to speak of.
    let gray = Image {
        format: TextureFormat::L8,
        levels: vec![Level {
            width: 1,
            height: 1,
            data: vec![0],
        }],
        palette: Vec::new(),
    };
    assert_eq!(gray.transparency(), Transparency::None);
}

#[test]
fn a_texture_is_given_the_transparency_its_image_has_unless_told_otherwise() {
    let world = world();
    let clear = rgba(2, 2, |i| [1, 2, 3, if i == 0 { 0 } else { 255 }]);
    let soft = rgba(2, 2, |i| [1, 2, 3, i as u8 * 60]);
    for (image, option, alpha, masked) in [
        (clear.clone(), None, false, true),
        (soft.clone(), None, true, false),
        (soft.clone(), Some(Transparency::None), false, false),
        (clear, Some(Transparency::Alpha), true, false),
    ] {
        let mut editor = world.editor();
        let options = TextureOptions {
            transparency: option,
            ..TextureOptions::default()
        };
        import_texture(&mut editor, &world.classes, "T", image, false, options).unwrap();
        let package = world.written(&editor);
        let (tags, _) = world.texture(&package, 1);
        let flag = |name| tag(&tags, name) == Some(&Value::Bool(true));
        assert_eq!((flag("bAlphaTexture"), flag("bMasked")), (alpha, masked));
    }
}

#[test]
fn a_lod_set_is_a_value_of_the_games_enum() {
    let world = world();
    let lod = |text: &str| {
        let mut editor = world.editor();
        let options = TextureOptions {
            lod_set: Some(text.to_string()),
            ..TextureOptions::default()
        };
        let image = rgba(2, 2, |_| [0; 4]);
        import_texture(&mut editor, &world.classes, "T", image, false, options)?;
        let package = world.written(&editor);
        Ok::<_, ImportError>(world.texture(&package, 1).0)
    };
    // By name, with or without what the values start with, in any case, or
    // by number. The default, `World`, isn't a tag.
    for text in ["Interface", "LODSET_Interface", "interface", "5"] {
        assert_eq!(
            tag(&lod(text).unwrap(), "LODSet"),
            Some(&Value::Byte(5)),
            "{}",
            text
        );
    }
    assert_eq!(tag(&lod("World").unwrap(), "LODSet"), None);
    for text in ["Nope", "8", "-1"] {
        let message = lod(text).unwrap_err().to_string();
        assert!(
            message.starts_with(&format!("{} isn't a ", text))
                && message.contains("LODSET_Interface, LODSET_RenderMap"),
            "{}",
            message
        );
    }
}

/// Adds an export of class `Engine.<class>` called `name` to `editor`,
/// with `flags`, whose data is `tags` (each a name and the bytes after
/// it), the `None` that ends them, and `native` saved after them.
fn add_object(
    editor: &mut PackageEditor,
    class: &str,
    name: &str,
    flags: u32,
    tags: &[(&str, Vec<u8>)],
    native: Native,
) -> ObjectRef {
    let engine = editor
        .import("Core", "Package", ObjectRef::Null, "Engine")
        .unwrap();
    let class = editor.import("Core", "Class", engine, class).unwrap();
    let mut tagged = Vec::new();
    for (tag, rest) in tags {
        tagged.extend(common::index(editor.name(tag) as i32));
        tagged.extend(rest);
    }
    tagged.extend(common::index(editor.name("None") as i32));
    let (version, licensee) = (editor.summary.version(), editor.summary.licensee_version());
    editor.add(
        class,
        ObjectRef::Null,
        name,
        usagi_pkg::ObjectFlags(flags),
        move |offset| {
            let mut data = tagged.clone();
            if let Some(native) = &native {
                let mut saver =
                    usagi_pkg::archive::Saver::new(version, licensee).at(offset + data.len());
                native(&mut saver);
                data.extend(saver.into_bytes());
            }
            Ok(data)
        },
    )
}

/// A `Palette` tag referring to `object`.
fn palette_tag(object: ObjectRef) -> (&'static str, Vec<u8>) {
    let index = match object {
        ObjectRef::Export(i) => i as i32 + 1,
        ObjectRef::Import(i) => -(i as i32) - 1,
        ObjectRef::Null => 0,
    };
    ("Palette", [vec![0x05], common::index(index)].concat())
}

/// A texture's mipmaps: one, `width`×`height`, of `pixels`.
fn mips(width: i32, height: i32, pixels: Vec<u8>) -> Texture {
    let mut texture = texture_from_image(&rgba(2, 2, |_| [0; 4])).unwrap().texture;
    texture.mips.truncate(1);
    let mip = &mut texture.mips[0];
    (mip.u_size, mip.v_size) = (width, height);
    mip.data.items = pixels;
    texture
}

/// Native data, saved by a saver at its offset in the file.
type Native = Option<Box<dyn Fn(&mut usagi_pkg::archive::Saver) + Send + Sync>>;

fn native<T: usagi_pkg::archive::Serialize + Clone + Send + Sync + 'static>(value: T) -> Native {
    Some(Box::new(move |saver| {
        value.clone().serialize(saver).unwrap()
    }))
}

#[test]
fn a_texture_objects_image_is_read_with_its_format_mask_and_palette() {
    let world = world();
    let mut editor = world.editor();
    let image = rgba(4, 4, |i| [i as u8 * 16, 100, 200, 255]);
    let options = TextureOptions::default();
    let rgba_texture = import_texture(
        &mut editor,
        &world.classes,
        "Rgba",
        image.clone(),
        true,
        options,
    )
    .unwrap();
    let colors = vec![
        Color {
            r: 1,
            g: 2,
            b: 3,
            a: 255,
        },
        Color {
            r: 4,
            g: 5,
            b: 6,
            a: 255,
        },
    ];
    let palette = add_object(
        &mut editor,
        "Palette",
        "Pal",
        0x0007_0004,
        &[],
        native(usagi_pkg::Palette { colors }),
    );
    // `bMasked=True`: the value is the tag's array bit, and its size 0.
    let masked = ("bMasked", vec![0x80 | 0x50 | 3, 0]);
    let paletted = add_object(
        &mut editor,
        "Texture",
        "Paletted",
        0x0007_0004,
        &[palette_tag(palette), masked],
        native(mips(2, 1, vec![0, 1])),
    );
    let other = editor
        .import("Core", "Package", ObjectRef::Null, "Other")
        .unwrap();
    let missing = editor
        .import("Engine", "Palette", other, "Missing")
        .unwrap();
    let lost = add_object(
        &mut editor,
        "Texture",
        "Lost",
        0x0007_0004,
        &[palette_tag(missing)],
        native(mips(1, 1, vec![0])),
    );
    let wrong = add_object(
        &mut editor,
        "Texture",
        "Wrong",
        0x0007_0004,
        &[palette_tag(rgba_texture)],
        native(mips(1, 1, vec![0])),
    );
    // A palette cut short, and one whose tags are.
    let short_palette = add_object(&mut editor, "Palette", "ShortPal", 0x0007_0004, &[], None);
    let bad_tags = add_object(
        &mut editor,
        "Palette",
        "BadTags",
        0x0007_0004,
        &[("Junk", vec![0x05])],
        None,
    );
    let uses_short = add_object(
        &mut editor,
        "Texture",
        "UsesShort",
        0x0007_0004,
        &[palette_tag(short_palette)],
        native(mips(1, 1, vec![0])),
    );
    let uses_bad_tags = add_object(
        &mut editor,
        "Texture",
        "UsesBadTags",
        0x0007_0004,
        &[palette_tag(bad_tags)],
        native(mips(1, 1, vec![0])),
    );
    // Its mipmap is cut short; its tags are; its state frame is.
    let short = add_object(&mut editor, "Texture", "Short", 0x0007_0004, &[], None);
    let junk = add_object(
        &mut editor,
        "Texture",
        "Junk",
        0x0007_0004,
        &[("Junk", vec![0x05])],
        None,
    );
    let stack = add_object(&mut editor, "Texture", "Stack", 0x0207_0004, &[], None);
    let package = world.written(&editor);
    let packages = world.classes.packages();
    let read = |object: ObjectRef| {
        let ObjectRef::Export(export) = object else {
            unreachable!()
        };
        Image::from_texture_object(packages, &package, export)
    };

    let read_rgba = read(rgba_texture).unwrap();
    assert_eq!(read_rgba.format, TextureFormat::Rgba8);
    assert_eq!(read_rgba.levels.len(), 3);
    assert_eq!(read_rgba.levels[0], image.levels[0]);
    // P8 by default, the palette's colours, the first transparent.
    let read_paletted = read(paletted).unwrap();
    assert_eq!(read_paletted.format, TextureFormat::P8);
    assert_eq!(
        read_paletted.pixels(),
        usagi_io::Pixels::Rgba(vec![0, 0, 0, 0, 4, 5, 6, 255])
    );

    let unsupported = |object, why: &str| {
        assert_eq!(read(object), Err(Unusable::Unsupported(why.to_string())));
    };
    let malformed = |object| match read(object) {
        Err(Unusable::Malformed(why)) => why,
        other => panic!("{:?}", other),
    };
    unsupported(palette, "it's a Palette, not a Texture");
    unsupported(lost, "its palette, Palette'Other.Missing', can't be found");
    assert_eq!(
        malformed(wrong),
        "its palette, Texture'MyPkg.Rgba', isn't a palette"
    );
    assert!(
        malformed(uses_short).starts_with("its palette, Palette'MyPkg.ShortPal': "),
        "{:?}",
        read(uses_short)
    );
    assert!(malformed(uses_bad_tags).starts_with("its palette, Palette'MyPkg.BadTags': "));
    for object in [short, junk, stack] {
        malformed(object);
    }
}

#[test]
fn textures_before_their_mipmaps_were_stored_so_arent_read() {
    let world = world();
    let mut editor = PackageEditor::create("Old", 0x9E2A83C1, 83, 0).unwrap();
    add_object(&mut editor, "Texture", "T", 0x0007_0004, &[], None);
    let bytes = editor.to_bytes(world.classes.packages()).unwrap();
    let package = Arc::new(Package::from_bytes(&bytes).unwrap());
    assert_eq!(
        Image::from_texture_object(world.classes.packages(), &package, 0),
        Err(Unusable::Unsupported(format!(
            "textures before version {} aren't read",
            usagi_pkg::TEXTURE_MIPS_VERSION
        )))
    );
}

#[test]
fn a_texture_s_preview_is_its_picture_no_taller_than_asked() {
    let world = world();
    let mut editor = world.editor();
    let image = rgba(4, 4, |i| [i as u8 * 16, 100, 200, 255]);
    let options = TextureOptions::default();
    import_texture(
        &mut editor,
        &world.classes,
        "T",
        image.clone(),
        true,
        options.clone(),
    )
    .unwrap();
    import_texture(&mut editor, &world.classes, "One", image, false, options).unwrap();
    // A texture with no mipmaps.
    add_object(
        &mut editor,
        "Texture",
        "Empty",
        0x0007_0004,
        &[],
        native(mips(1, 1, Vec::new())),
    );
    let package = world.written(&editor);
    let packages = world.classes.packages();
    let find = |name: &str| {
        (0..package.exports().len())
            .find(|&i| package.object_name(ObjectRef::Export(i)) == Some(name))
            .unwrap()
    };
    let preview = usagi_io::preview(packages, &package, find("T"), 2)
        .unwrap()
        .unwrap();
    assert_eq!(preview.about, "TEXF_RGBA8, 4×4, 3 mipmaps");
    assert_eq!(
        (preview.image.levels.len(), preview.image.levels[0].height),
        (1, 2)
    );
    let one = usagi_io::preview(packages, &package, find("One"), 8)
        .unwrap()
        .unwrap();
    assert_eq!(one.about, "TEXF_RGBA8, 4×4, 1 mipmap");
    assert!(matches!(
        usagi_io::preview(packages, &package, find("Empty"), 2),
        Some(Err(Unusable::Unsupported(_)))
    ));
    // A group has none, and neither has a class, whose class is `Class`.
    assert_eq!(
        usagi_io::preview(packages, &package, find("Walls"), 2),
        None
    );
    let engine = packages.get("Engine").unwrap();
    let class = (0..engine.exports().len())
        .find(|&i| engine.object_name(ObjectRef::Export(i)) == Some("Texture"))
        .unwrap();
    assert!(usagi_io::preview::previewer(&engine, class).is_none());
    assert_eq!(usagi_io::preview::PREVIEWERS[0].class, "Engine.Texture");
}

/// `TEXTURE IMPORT`'s tags for `made`, with `properties` and a palette, in
/// a game `engine` makes with `change`.
fn editor_tags_in(
    change: impl Fn(Vec<(&'static str, PropertyKind)>, i32) -> Vec<(&'static str, PropertyKind)>,
    made: &usagi_io::EditorTexture,
    properties: &usagi_io::EditorProperties,
    palette: ObjectRef,
) -> Result<Vec<(String, Value)>, ImportError> {
    let dir = tempfile::tempdir().unwrap();
    engine(dir.path(), &["A", "R", "G", "B"], change);
    let classes = CompiledClasses::new(Arc::new(Packages::new(vec![SearchPath::from_pattern(
        dir.path(),
        "*.u",
    )])));
    let tags = usagi_io::editor_texture_tags(&classes, made, properties, palette)?;
    Ok(tags.into_iter().map(|t| (t.name, t.value)).collect())
}

fn p8_made() -> usagi_io::EditorTexture {
    let mut palette = vec![Color::default(); 256];
    palette[1] = Color {
        r: 10,
        g: 20,
        b: 30,
        a: 255,
    };
    let image = Image {
        format: TextureFormat::P8,
        levels: vec![Level {
            width: 2,
            height: 1,
            data: vec![1, 1],
        }],
        palette,
    };
    let options = usagi_io::EditorOptions {
        masked: true,
        ..Default::default()
    };
    usagi_io::editor_texture(image, &options).unwrap()
}

#[test]
fn texture_imports_tags_are_what_differs_from_the_defaults_in_order() {
    let made = p8_made();
    let properties = usagi_io::EditorProperties {
        lod_set: Some(3),
        normal_lod: 2,
        u_clamp: Some(true),
        v_clamp: Some(false),
    };
    let palette = ObjectRef::Export(4);
    let tags = editor_tags_in(|p, _| p, &made, &properties, palette).unwrap();
    let names: Vec<_> = tags.iter().map(|(n, _)| n.as_str()).collect();
    // `Format` is P8, the default; `VClampMode` is `TC_Wrap`, the default.
    assert_eq!(
        names,
        [
            "Palette",
            "LODSet",
            "UBits",
            "USize",
            "VSize",
            "UClamp",
            "VClamp",
            "MipZero",
            "bMasked",
            "MaxColor",
            "NormalLOD",
            "UClampMode"
        ]
    );
    assert_eq!(tag(&tags, "Palette"), Some(&Value::Object(palette)));
    assert_eq!(tag(&tags, "LODSet"), Some(&Value::Byte(3)));
    assert_eq!(tag(&tags, "UClampMode"), Some(&Value::Byte(1)));
    assert_eq!(tag(&tags, "NormalLOD"), Some(&Value::Int(2)));
    assert_eq!(
        tag(&tags, "MaxColor"),
        Some(&Value::Color {
            r: 10,
            g: 20,
            b: 30,
            a: 255
        })
    );
    // With `Palette` last, it's last; without a palette, no tag; with no
    // `MipZero` (G16), none.
    let last = |mut p: Vec<(&'static str, PropertyKind)>, _| {
        let palette = p.remove(0);
        p.push(palette);
        p
    };
    let tags = editor_tags_in(last, &made, &properties, palette).unwrap();
    assert_eq!(tags.last().unwrap().0, "Palette");
    let tags = editor_tags_in(|p, _| p, &made, &Default::default(), ObjectRef::Null).unwrap();
    assert!(tag(&tags, "Palette").is_none());
    let g16 = usagi_io::editor_texture(
        Image {
            format: TextureFormat::G16,
            levels: vec![Level {
                width: 1,
                height: 1,
                data: vec![0, 0],
            }],
            palette: Vec::new(),
        },
        &Default::default(),
    )
    .unwrap();
    let tags = editor_tags_in(|p, _| p, &g16, &Default::default(), ObjectRef::Null).unwrap();
    assert!(tag(&tags, "MipZero").is_none());
    assert_eq!(tag(&tags, "Format"), Some(&Value::Byte(10)));
}

#[test]
fn texture_imports_tags_need_the_engines_texture() {
    let made = p8_made();
    let clamped = usagi_io::EditorProperties {
        u_clamp: Some(true),
        ..Default::default()
    };
    let error =
        |change: fn(Vec<(&'static str, PropertyKind)>) -> Vec<(&'static str, PropertyKind)>,
         properties: &usagi_io::EditorProperties,
         palette: ObjectRef| {
            editor_tags_in(move |p, _| change(p), &made, properties, palette)
                .unwrap_err()
                .to_string()
        };
    assert_eq!(
        error(
            |mut p| {
                p.retain(|(n, _)| *n != "Format");
                p
            },
            &Default::default(),
            ObjectRef::Null
        ),
        "Engine.Texture has no property Format"
    );
    assert_eq!(
        error(
            |mut p| {
                p.iter_mut().find(|(n, _)| *n == "UClampMode").unwrap().1 = PropertyKind::Int;
                p
            },
            &clamped,
            ObjectRef::Null
        ),
        "Engine.Texture's UClampMode isn't an enum"
    );
    assert_eq!(
        error(
            |mut p| {
                p.retain(|(n, _)| *n != "MaxColor");
                p
            },
            &Default::default(),
            ObjectRef::Null
        ),
        "Engine.Texture's MaxColor isn't a Color"
    );
    assert_eq!(
        error(
            |mut p| {
                p.retain(|(n, _)| *n != "NormalLOD");
                p
            },
            &Default::default(),
            ObjectRef::Null
        ),
        "Engine.Texture has no property NormalLOD"
    );
    assert_eq!(
        error(
            |mut p| {
                p.retain(|(n, _)| *n != "Palette");
                p
            },
            &Default::default(),
            ObjectRef::Export(0)
        ),
        "Engine.Texture has no property Palette"
    );
    // A struct that isn't a `Color` isn't written as a tag.
    let dir = tempfile::tempdir().unwrap();
    engine(dir.path(), &["=Pixel", "A", "R", "G", "B"], |p, _| p);
    let classes = CompiledClasses::new(Arc::new(Packages::new(vec![SearchPath::from_pattern(
        dir.path(),
        "*.u",
    )])));
    let error =
        usagi_io::editor_texture_tags(&classes, &made, &Default::default(), ObjectRef::Null)
            .unwrap_err();
    assert!(
        error.to_string().contains("isn't written as a tag"),
        "{error}"
    );
    // No `Engine.Texture`, or one whose defaults can't be worked out.
    let none = CompiledClasses::new(Arc::new(Packages::new(Vec::new())));
    let error = usagi_io::editor_texture_tags(&none, &made, &Default::default(), ObjectRef::Null)
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Engine.Texture isn't in the game's packages"
    );
    let dir = tempfile::tempdir().unwrap();
    let mut b = Builder::new();
    let nowhere = b.package("Nowhere");
    let lost = b.import("Core", "Class", nowhere, "Lost");
    let texture = b.export(0, 0, "Texture");
    b.set_class(texture, lost, 0, Vec::new());
    b.write(dir.path(), "Engine.u");
    let classes = CompiledClasses::new(Arc::new(Packages::new(vec![SearchPath::from_pattern(
        dir.path(),
        "*.u",
    )])));
    let error =
        usagi_io::editor_texture_tags(&classes, &made, &Default::default(), ObjectRef::Null)
            .unwrap_err();
    assert!(
        error.to_string().contains("defaults can't be worked out"),
        "{error}"
    );
}

#[test]
fn a_font_pages_tags_are_its_size_format_and_lod_set_none() {
    let page = |alpha: bool| usagi_io::FontPage {
        name: "F_PageA".into(),
        image: rgba(4, 2, |_| [0; 4]),
        alpha,
    };
    let world = world();
    let tags = usagi_io::font_page_tags(&world.classes, &page(true)).unwrap();
    let tags: Vec<_> = tags.into_iter().map(|t| (t.name, t.value)).collect();
    let names: Vec<_> = tags.iter().map(|(n, _)| n.as_str()).collect();
    // `LODSet` is 0 (`LODSET_None`), not the default 1; no `MipZero`.
    // `MaxColor` is white, which this game's default (none) isn't.
    assert_eq!(
        names,
        [
            "Format",
            "LODSet",
            "UBits",
            "VBits",
            "USize",
            "VSize",
            "UClamp",
            "VClamp",
            "bAlphaTexture",
            "MaxColor"
        ]
    );
    assert_eq!(tag(&tags, "LODSet"), Some(&Value::Byte(0)));
    let tags = usagi_io::font_page_tags(&world.classes, &page(false)).unwrap();
    assert!(tags.iter().any(|t| t.name == "bMasked"));
    // No `Engine.Texture`, or no `LODSet`.
    let none = CompiledClasses::new(Arc::new(Packages::new(Vec::new())));
    let error = usagi_io::font_page_tags(&none, &page(true)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Engine.Texture isn't in the game's packages"
    );
    let dir = tempfile::tempdir().unwrap();
    engine(dir.path(), &["A", "R", "G", "B"], |mut p, _| {
        p.retain(|(n, _)| *n != "LODSet");
        p
    });
    let classes = CompiledClasses::new(Arc::new(Packages::new(vec![SearchPath::from_pattern(
        dir.path(),
        "*.u",
    )])));
    let error = usagi_io::font_page_tags(&classes, &page(true)).unwrap_err();
    assert_eq!(error.to_string(), "Engine.Texture has no property LODSet");
}
