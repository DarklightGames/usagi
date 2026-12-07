mod common;

use common::{ExportBytes, PackageBytes, SummaryBytes, index, name};
use usagi_pkg::archive::{Archive, FString, LazyArray, Loader, NameRef, Saver, Serialize};
use usagi_pkg::{
    Color, Mipmap, ObjectRef, PALETTE_ALPHA_VERSION, Package, Palette,
    SOUND_GROUP_SOUNDS_LICENSEE_VERSION, Sound, SoundGroup, Texture, TextureFormat,
};

/// A package at `version` and `licensee` whose names are `None` and `WAV`,
/// with an export of each data.
fn package_at(version: u32, licensee: u32, data: &[Vec<u8>]) -> Package {
    let bytes = PackageBytes {
        summary: SummaryBytes {
            file_version: version | licensee << 16,
            ..SummaryBytes::default()
        },
        names: vec![name("None"), name("WAV")],
        imports: Vec::new(),
        exports: data
            .iter()
            .map(|data| ExportBytes {
                size: data.len() as i32,
                ..ExportBytes::default()
            })
            .collect(),
        data: data.to_vec(),
    }
    .bytes();
    let mut package = Package::from_bytes(&bytes).unwrap();
    package.name = "MyPkg".to_string();
    package
}

fn package(version: u32, licensee: u32) -> Package {
    package_at(version, licensee, &[])
}

/// Writes `value` as if at `file_offset` in the file.
fn saved<T: Serialize>(package: &Package, mut value: T, file_offset: usize) -> Vec<u8> {
    let summary = &package.summary;
    let mut saver = Saver::new(summary.version(), summary.licensee_version()).at(file_offset);
    assert_eq!(saver.file_offset(), file_offset);
    value.serialize(&mut saver).unwrap();
    saver.into_bytes()
}

/// Reads a `T` from `bytes`, as if at `file_offset` in the file, and checks
/// that it's all of them, and that it can't be read from fewer.
fn loaded<T: Serialize + std::fmt::Debug>(
    package: &Package,
    bytes: &[u8],
    file_offset: usize,
) -> T {
    for len in 0..bytes.len() {
        let mut loader = Loader::new(package, &bytes[..len]).at(file_offset);
        assert!(
            T::default().serialize(&mut loader).is_err(),
            "{} bytes",
            len
        );
    }
    let mut loader = Loader::new(package, bytes).at(file_offset);
    assert_eq!(loader.file_offset(), file_offset);
    let mut value = T::default();
    value.serialize(&mut loader).unwrap();
    assert_eq!(loader.pos(), bytes.len(), "{:?}", value);
    value
}

fn lazy(items: &[u8]) -> LazyArray<u8> {
    LazyArray {
        seek_pos: None,
        items: items.to_vec(),
    }
}

#[test]
fn a_lazy_array_starts_with_where_it_ends_in_the_file() {
    let package = package(128, 29);
    let bytes = saved(&package, lazy(&[1, 2, 3]), 0x100);
    // SeekPos (0x100 + 4 + 1 + 3), the count, the bytes.
    assert_eq!(bytes, [0x08, 0x01, 0, 0, 3, 1, 2, 3]);
    let array: LazyArray<u8> = loaded(&package, &bytes, 0x100);
    assert_eq!(array.seek_pos, Some(0x108));
    assert_eq!(array.items, [1, 2, 3]);
    // Read elsewhere in the file, it ends before its SeekPos says: the
    // engine carries on from SeekPos.
    let mut padded = bytes.clone();
    padded.extend([0xAA, 0xBB]);
    let array: LazyArray<u8> = loaded(&package, &padded, 0x100 - 2);
    assert_eq!(array.items, [1, 2, 3]);
    // Or after it.
    let mut loader = Loader::new(&package, &bytes).at(0x101);
    let error = lazy(&[]).serialize(&mut loader).unwrap_err();
    assert_eq!(
        error.to_string(),
        "invalid data at offset 0: the lazy array ends at 0x109, after its SeekPos, 0x108"
    );
}

#[test]
fn a_lazy_array_before_version_62_is_only_the_array() {
    let package = package(61, 0);
    let bytes = saved(&package, lazy(&[7, 8]), 0x100);
    assert_eq!(bytes, [2, 7, 8]);
    let array: LazyArray<u8> = loaded(&package, &bytes, 0x100);
    assert_eq!(array, lazy(&[7, 8]));
    // A negative count.
    let mut loader = Loader::new(&package, &[0x81]);
    let error = lazy(&[]).serialize(&mut loader).unwrap_err();
    assert_eq!(
        error.to_string(),
        "invalid data at offset 0: the lazy array has -1 items"
    );
}

fn mip(pixels: &[u8], size: i32, bits: u8) -> Mipmap {
    Mipmap {
        data: lazy(pixels),
        u_size: size,
        v_size: size,
        u_bits: bits,
        v_bits: bits,
    }
}

#[test]
fn textures_are_their_mipmaps() {
    let package = package(128, 29);
    let texture = Texture {
        mips: vec![mip(&[1, 2, 3, 4], 2, 1), mip(&[5], 1, 0)],
    };
    let bytes = saved(&package, texture.clone(), 0x40);
    let mut expected = vec![2];
    expected.extend(0x4Ai32.to_le_bytes());
    expected.extend([4, 1, 2, 3, 4]);
    expected.extend([2, 0, 0, 0, 2, 0, 0, 0, 1, 1]);
    expected.extend(0x5Ai32.to_le_bytes());
    expected.extend([1, 5]);
    expected.extend([1, 0, 0, 0, 1, 0, 0, 0, 0, 0]);
    assert_eq!(bytes, expected);
    let read: Texture = loaded(&package, &bytes, 0x40);
    assert_eq!(read.mips.len(), 2);
    assert_eq!(read.mips[0].data.seek_pos, Some(0x4A));
    assert_eq!(read.mips[1].u_size, 1);
    assert_eq!(read.mips[1].data.items, [5]);
}

#[test]
fn a_texture_is_read_where_its_data_is_in_the_file() {
    // The export's data, a tagged-properties `None` then a texture, written
    // for where the export is in the file.
    let texture = || Texture {
        mips: vec![mip(&[9, 9], 1, 0)],
    };
    let data = |package: &Package, offset: usize| {
        let mut data = index(0);
        data.extend(saved(package, texture(), offset + 1));
        data
    };
    let placeholder = package_at(128, 29, &[data(&package(128, 29), 0)]);
    let offset = placeholder.exports()[0].serial_offset.unwrap() as usize;
    let package = package_at(128, 29, &[data(&placeholder, offset)]);
    let (read, end) = package.texture(0, 1).unwrap();
    assert_eq!(end, package.export_data(0).len());
    assert_eq!(read.mips[0].data.items, [9, 9]);
    // Read as if the data were at the start of the file, its SeekPos is
    // past the end.
    let mut loader = Loader::new(&package, package.export_data(0));
    loader.seek(1);
    assert!(Texture::default().serialize(&mut loader).is_err());
    // Packages before version 84 can have two arrays of mipmaps.
    let old = package_at(83, 0, &[data(&placeholder, offset)]);
    assert_eq!(
        old.texture(0, 1).unwrap_err().to_string(),
        "invalid data at offset 1: textures before version 84 aren't read"
    );
}

#[test]
fn texture_formats_are_the_engines() {
    let names: Vec<String> = (0..=12)
        .map(|value| TextureFormat::from_byte(value).name())
        .collect();
    assert_eq!(
        names,
        [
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
            "format 12",
        ]
    );
    assert_eq!(TextureFormat::from_byte(255), TextureFormat::Unknown(255));
    let dxt: Vec<u8> = (0..=12)
        .filter(|&value| TextureFormat::from_byte(value).is_dxt())
        .collect();
    assert_eq!(dxt, [3, 7, 8]);
}

#[test]
fn palettes_are_their_colours_red_first() {
    let package = package(128, 29);
    let palette = Palette {
        colors: vec![
            Color {
                r: 1,
                g: 2,
                b: 3,
                a: 4,
            },
            Color {
                r: 5,
                g: 6,
                b: 7,
                a: 0,
            },
        ],
    };
    let bytes = saved(&package, palette.clone(), 0);
    assert_eq!(bytes, [2, 1, 2, 3, 4, 5, 6, 7, 0]);
    assert_eq!(loaded::<Palette>(&package, &bytes, 0), palette);
    // Before version 66, the engine makes every colour opaque, but writes
    // the alpha it has.
    let old = package_at(u32::from(PALETTE_ALPHA_VERSION) - 1, 0, &[]);
    assert_eq!(saved(&old, palette.clone(), 0), bytes);
    let read: Palette = loaded(&old, &bytes, 0);
    assert_eq!(
        read.colors.iter().map(|c| c.a).collect::<Vec<_>>(),
        [255, 255]
    );
    assert_eq!(read.colors[1].b, 7);
}

#[test]
fn sounds_are_their_file_type_likelihood_and_data() {
    let package = package(128, 29);
    let sound = Sound {
        file_type: NameRef(1),
        likelihood: Some(0.5),
        data: lazy(&[1, 2]),
    };
    let bytes = saved(&package, sound.clone(), 0);
    let mut expected = vec![1];
    expected.extend(0.5f32.to_le_bytes());
    expected.extend(12i32.to_le_bytes());
    expected.extend([2, 1, 2]);
    assert_eq!(bytes, expected);
    let read: Sound = loaded(&package, &bytes, 0);
    assert_eq!((read.file_type, read.likelihood), (NameRef(1), Some(0.5)));
    assert_eq!(read.data.items, [1, 2]);
    // No likelihood before licensee version 2.
    let package = package_at(128, 1, &[]);
    let sound = Sound {
        likelihood: None,
        ..sound
    };
    let bytes = saved(&package, sound, 0);
    assert_eq!(bytes, [1, 8, 0, 0, 0, 2, 1, 2]);
    let read: Sound = loaded(&package, &bytes, 0);
    assert_eq!(read.likelihood, None);
}

#[test]
fn sound_groups_are_their_sounds_or_their_package() {
    // From licensee version 27, its sounds.
    let package = package_at(128, 29, &[vec![0]]);
    let group = SoundGroup {
        package: None,
        sounds: Some(vec![ObjectRef::Null, ObjectRef::Export(0)]),
    };
    let bytes = saved(&package, group.clone(), 0);
    assert_eq!(bytes, [2, 0, 1]);
    assert_eq!(loaded::<SoundGroup>(&package, &bytes, 0), group);
    // An object out of range.
    let mut loader = Loader::new(&package, &[1, 2]);
    assert!(SoundGroup::default().serialize(&mut loader).is_err());
    // Before, the package they're in.
    let package = package_at(128, SOUND_GROUP_SOUNDS_LICENSEE_VERSION as u32 - 1, &[]);
    let group = SoundGroup {
        package: Some(FString::Latin1(b"Pkg\0".to_vec())),
        sounds: None,
    };
    let bytes = saved(&package, group.clone(), 0);
    assert_eq!(bytes, [4, b'P', b'k', b'g', 0]);
    assert_eq!(loaded::<SoundGroup>(&package, &bytes, 0), group);
}

fn sized(u: i32, v: i32, bytes: usize) -> Mipmap {
    Mipmap {
        data: LazyArray {
            seek_pos: None,
            items: vec![0; bytes],
        },
        u_size: u,
        v_size: v,
        u_bits: u.ilog2() as u8,
        v_bits: v.ilog2() as u8,
    }
}

fn spec(format: TextureFormat, size: i32) -> usagi_pkg::TextureSpec {
    usagi_pkg::TextureSpec {
        format,
        u_size: size,
        v_size: size,
        u_bits: size.ilog2() as u8,
        v_bits: size.ilog2() as u8,
        u_clamp: size,
        v_clamp: size,
        has_palette: format == TextureFormat::P8,
    }
}

#[test]
fn mipmap_sizes_are_what_the_renderer_uploads() {
    use TextureFormat::*;
    assert_eq!(Rgba8.mip_bytes(4, 2), Some(32));
    assert_eq!(G16.mip_bytes(4, 2), Some(16));
    assert_eq!(P8.mip_bytes(4, 2), Some(8));
    assert_eq!(L8.mip_bytes(4, 2), Some(8));
    assert_eq!(Dxt1.mip_bytes(8, 8), Some(32));
    assert_eq!(Dxt3.mip_bytes(8, 8), Some(64));
    assert_eq!(Dxt5.mip_bytes(8, 4), Some(32));
    // A block is 4 by 4, so a smaller side counts as 4.
    assert_eq!(Dxt1.mip_bytes(1, 1), Some(8));
    assert_eq!(Dxt5.mip_bytes(2, 1), Some(16));
    assert_eq!(Rgba7.mip_bytes(4, 2), Some(32));
    assert_eq!(Rgb16.mip_bytes(4, 2), Some(16));
    assert_eq!(Rgb8.mip_bytes(4, 2), Some(24));
    for format in [NoData, RrrGggBbb, Unknown(40)] {
        assert_eq!(format.mip_bytes(4, 4), None, "{:?}", format);
    }
}

#[test]
fn a_texture_that_meets_the_requirements_has_no_problems() {
    let rgba = Texture {
        mips: vec![sized(4, 4, 64), sized(2, 2, 16), sized(1, 1, 4)],
    };
    assert!(rgba.problems(&spec(TextureFormat::Rgba8, 4)).is_empty());
    // A chain that stops early, and DXT's block minimum.
    let dxt = Texture {
        mips: vec![sized(8, 8, 64), sized(4, 4, 16), sized(2, 2, 16)],
    };
    assert!(dxt.problems(&spec(TextureFormat::Dxt3, 8)).is_empty());
    // A mipmap after the first with no data is tolerated.
    let empty = Texture {
        mips: vec![sized(2, 2, 4), sized(1, 1, 0)],
    };
    assert!(empty.problems(&spec(TextureFormat::P8, 2)).is_empty());
    // Not square, so the smaller side stops halving at 1.
    let wide = Texture {
        mips: vec![sized(4, 1, 16), sized(2, 1, 8), sized(1, 1, 4)],
    };
    let mut wide_spec = spec(TextureFormat::Rgba8, 4);
    wide_spec.v_size = 1;
    wide_spec.v_bits = 0;
    wide_spec.v_clamp = 1;
    assert!(wide.problems(&wide_spec).is_empty());
}

fn problems(texture: &Texture, spec: &usagi_pkg::TextureSpec) -> String {
    texture.problems(spec).join(" | ")
}

#[test]
fn what_the_engine_would_get_wrong_is_reported() {
    let good = Texture {
        mips: vec![sized(4, 4, 64)],
    };
    let rgba = spec(TextureFormat::Rgba8, 4);

    let mut s = rgba.clone();
    s.u_size = 3;
    assert!(problems(&good, &s).contains("USize 3 isn't a power of two"));
    s.u_size = 0;
    assert!(problems(&good, &s).contains("USize 0 isn't"));
    let mut s = rgba.clone();
    s.v_bits = 3;
    assert!(problems(&good, &s).contains("VBits is 3, but VSize 4 is 2^2"));
    let mut s = rgba.clone();
    s.u_clamp = 5;
    s.v_clamp = -1;
    let found = problems(&good, &s);
    assert!(
        found.contains("UClamp 5 isn't between 0 and USize 4"),
        "{}",
        found
    );
    assert!(found.contains("VClamp -1"), "{}", found);

    let mut s = spec(TextureFormat::Rgb8, 4);
    s.has_palette = false;
    assert!(problems(&good, &s).contains("TEXF_RGB8 can't be uploaded"));
    // `L8` has a size, and no way to be drawn.
    let mut l8 = spec(TextureFormat::L8, 4);
    l8.has_palette = false;
    assert!(problems(&good, &l8).contains("TEXF_L8 can't be uploaded"));
    assert!(!problems(&good, &spec(TextureFormat::P8, 4)).is_empty());
    let mut s = spec(TextureFormat::P8, 4);
    s.has_palette = false;
    assert!(problems(&good, &s).contains("P8 texture has no palette"));
    let mut s = rgba.clone();
    s.has_palette = true;
    assert!(problems(&good, &s).contains("RGBA8 texture has a palette"));

    assert!(problems(&Texture::default(), &rgba).contains("no mipmaps"));
    // A mipmap's size, its bits, and its bytes.
    let wrong_size = Texture {
        mips: vec![sized(4, 4, 64), sized(4, 4, 16)],
    };
    assert!(problems(&wrong_size, &rgba).contains("mipmap 1 is 4 by 4, not 2 by 2"));
    let mut bits = sized(2, 2, 16);
    bits.u_bits = 3;
    let wrong_bits = Texture {
        mips: vec![sized(4, 4, 64), bits],
    };
    assert!(problems(&wrong_bits, &rgba).contains("mipmap 1's bits are 3 and 1, not 1 and 1"));
    let wrong_bytes = Texture {
        mips: vec![sized(4, 4, 63)],
    };
    assert!(
        problems(&wrong_bytes, &rgba)
            .contains("mipmap 0 has 63 bytes, but 4 by 4 in TEXF_RGBA8 needs 64")
    );
    // The first mipmap can't be empty.
    let first_empty = Texture {
        mips: vec![sized(4, 4, 0)],
    };
    assert!(problems(&first_empty, &rgba).contains("mipmap 0 has 0 bytes"));
}

#[test]
fn a_chain_longer_than_a_texture_is_deep_is_reported_by_size() {
    // Mipmap 40 would be shifted by more than a size has bits.
    let texture = Texture {
        mips: (0..40).map(|_| sized(1, 1, 4)).collect(),
    };
    let found = texture.problems(&spec(TextureFormat::Rgba8, 1));
    assert!(found.is_empty(), "{:?}", found);
}
