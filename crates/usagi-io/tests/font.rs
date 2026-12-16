//! UnrealEd's TrueType font factory, with fonts made for the tests.

#[path = "support/font.rs"]
mod support;

use std::path::{Path, PathBuf};

use support::{Spec, collection, font, write};
use usagi_io::{
    FontLibrary, TrueTypeOptions, Unusable, load_file_to_string, page_name, true_type_font,
};
use usagi_pkg::{FontCharacter, RemappedCharacter, TextureFormat};
use write_fonts::types::NameId;

/// A library of one font, `Test Regular`.
fn library() -> (tempfile::TempDir, FontLibrary) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "Test.ttf", &Spec::default());
    let library = FontLibrary::new(&[dir.path().to_path_buf()], &[]);
    (dir, library)
}

#[test]
fn fonts_are_found_by_family_or_full_name_nearest_the_weight_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let configured = dir.path().join("mine");
    let installed = dir.path().join("system");
    std::fs::create_dir_all(configured.join("deeper")).unwrap();
    std::fs::create_dir_all(&installed).unwrap();
    let light = write(
        &configured.join("deeper"),
        "Light.TTF",
        &Spec {
            family: "Sans",
            subfamily: "Light",
            weight: 300,
            ..Default::default()
        },
    );
    let bold = write(
        &configured,
        "Bold.ttf",
        &Spec {
            family: "Sans",
            subfamily: "Bold",
            weight: 700,
            ..Default::default()
        },
    );
    let italic = write(
        &configured,
        "Italic.otf",
        &Spec {
            family: "Sans",
            subfamily: "Italic",
            weight: 400,
            italic: true,
            ..Default::default()
        },
    );
    // Installed too, but the configured ones come first.
    let system = write(
        &installed,
        "Sans.ttf",
        &Spec {
            family: "Sans",
            ..Default::default()
        },
    );
    let other = write(
        &installed,
        "Other.ttf",
        &Spec {
            family: "Other",
            ..Default::default()
        },
    );
    std::fs::write(installed.join("notes.txt"), "not a font").unwrap();
    std::fs::write(installed.join("broken.ttf"), "not a font").unwrap();
    let library = FontLibrary::new(&[configured.clone()], &[installed.clone()]);
    let found = |name: &str, weight: i32, italic: bool| {
        let f = library.find(name, weight, italic).unwrap();
        (f.path, f.synthetic_italic)
    };
    assert_eq!(found("sans", 700, false), (bold.clone(), false));
    // No weight is 400: Light is nearer than Bold, and Italic isn't asked for.
    assert_eq!(found("Sans", 0, false), (light.clone(), false));
    assert_eq!(found("Sans", 300, false), (light.clone(), false));
    assert_eq!(found("Sans", 400, true), (italic.clone(), false));
    // By full name; asked for italic, leant.
    assert_eq!(found("Sans Bold", 400, true), (bold.clone(), true));
    assert_eq!(found("Other", 400, false), (other, false));
    assert!(library.find("Sans", 400, false).unwrap().bytes.len() > 100);
    // Only installed.
    let library = FontLibrary::new(&[], &[installed.clone()]);
    assert_eq!(library.find("Sans", 700, false).unwrap().path, system);
    // Not there.
    let error = library.find("Nope", 400, false).unwrap_err();
    assert_eq!(
        error,
        format!("there's no font \"Nope\" in {}", installed.display())
    );
    let error = FontLibrary::new(&[], &[])
        .find("Nope", 400, false)
        .unwrap_err();
    assert_eq!(error, "there's no font \"Nope\" in no folders");
    // A file that's gone by the time it's asked for.
    std::fs::remove_file(&bold).unwrap();
    let library = FontLibrary::new(&[configured.clone()], &[]);
    let unread = FontLibrary::new(&[configured], &[]);
    let _ = library.find("Sans", 300, false).unwrap();
    std::fs::remove_file(&light).unwrap();
    std::fs::remove_file(&italic).unwrap();
    // A file is read once, and kept.
    assert!(library.find("Sans", 700, false).is_ok());
    let error = unread.find("Sans", 700, false).unwrap_err();
    assert!(error.contains("Light.TTF"), "{error}");
}

#[test]
fn variable_fonts_named_instances_are_families_without_ribbi_words() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "Var.ttf",
        &Spec {
            family: "Bahn",
            instances: &[
                ("Regular", 400.0),
                ("Bold", 700.0),
                ("SemiLight Condensed", 350.0),
                ("Bold SemiCondensed", 700.0),
                ("Italic", 400.0),
            ],
            ..Default::default()
        },
    );
    let library = FontLibrary::new(&[dir.path().to_path_buf()], &[]);
    // "Bahn SemiCondensed" is a family; "Bahn Bold SemiCondensed" a full
    // name; "Bahn Bold" is the Bold of family "Bahn".
    for (name, weight, italic) in [
        ("Bahn SemiLight Condensed", 400, false),
        ("Bahn SemiCondensed", 700, false),
        ("Bahn Bold SemiCondensed", 400, false),
        ("Bahn Bold", 700, false),
        ("Bahn Regular", 400, false),
        ("Bahn", 400, true),
    ] {
        let found = library.find(name, weight, italic).unwrap();
        assert!(!found.synthetic_italic, "{name}");
    }
    // Drawn at an instance, the same as at the default (it has no
    // variations to apply).
    let options = TrueTypeOptions {
        font_name: "Bahn Bold".into(),
        chars: "A".into(),
        ..Default::default()
    };
    let at_bold = library.find("Bahn Bold", 700, false).unwrap();
    let made = true_type_font("F", &at_bold, &options).unwrap();
    assert_eq!(made.characters[usize::from(b'A')].u_size, 15);
}

#[test]
fn system_folders_are_the_platforms() {
    let folders = FontLibrary::system_folders();
    assert!(!folders.is_empty());
    if cfg!(target_os = "linux") {
        assert!(folders.contains(&PathBuf::from("/usr/share/fonts")));
    }
}

#[test]
fn properties_are_read_as_import_text_reads_them() {
    let mut options = TrueTypeOptions::default();
    assert_eq!(options.font_name, "MS Sans Serif");
    assert_eq!(
        (options.u_size, options.v_size, options.compression),
        (256, 256, 5)
    );
    for (name, text) in [
        ("fontname", "Bahnschrift Bold"),
        ("Height", " 13.5e1x"),
        ("USize", "512"),
        ("VSize", "+64"),
        ("XPad", "-2"),
        ("YPad", "x3"),
        ("AntiAlias", "True"),
        ("Italic", "\"1\""),
        ("Underline", "maybe"),
        ("Chars", "ab"),
        ("Compression", "8"),
        ("Gamma", "nope"),
        ("Nothing", "1"),
    ] {
        options.import_text(name, text);
    }
    assert_eq!(options.font_name, "Bahnschrift Bold");
    assert_eq!(options.height, 135.0);
    assert_eq!((options.u_size, options.x_pad, options.y_pad), (512, -2, 1));
    // `+64` doesn't start with a digit or `-`: left.
    assert_eq!(options.v_size, 256);
    assert!(options.anti_alias && options.italic && !options.underline);
    assert_eq!((options.chars.as_str(), options.compression), ("ab", 8));
    assert_eq!(options.gamma, 0.0);
    options.import_text("AntiAlias", "0");
    options.import_text("Height", "-.5");
    options.import_text("Kerning", "-");
    assert!(!options.anti_alias);
    assert_eq!((options.height, options.kerning), (-0.5, 0));
    options.import_text("Height", "2e");
    options.import_text("Kerning", "99999999999");
    assert_eq!(options.height, 2.0);
    assert_eq!(options.kerning, 1_215_752_191);
    options.import_text("Height", "1E+2");
    assert_eq!(options.height, 100.0);
    let names: Vec<_> = TrueTypeOptions::property_names().collect();
    assert_eq!(names.len(), 25);
    assert!(names.contains(&"UnicodeRange") && names.contains(&"Compression"));
    // usagi's own, on unless turned off.
    assert!(names.contains(&"Mipmaps") && options.mipmaps);
    options.import_text("mipmaps", "0");
    assert!(!options.mipmaps);
}

#[test]
fn characters_are_laid_out_in_rows_as_the_factory_lays_them_out() {
    let (_dir, library) = library();
    let found = library.find("Test", 400, false).unwrap();
    // 12 points is 16 pixels: ascent 13 (12.8), descent 3 (3.2), so each
    // cell is 16 tall. `A` is 11 wide (700 × 0.016), `a` 5, space 4.
    let options = TrueTypeOptions {
        font_name: "Test".into(),
        height: 12.0,
        u_size: 32,
        v_size: 32,
        x_pad: 1,
        y_pad: 2,
        chars: "AaA ".into(),
        ..Default::default()
    };
    let made = true_type_font("F", &found, &options).unwrap();
    assert!(!made.is_remapped);
    assert!(made.remap.is_empty());
    assert_eq!(made.characters.len(), 256);
    let at = |c: char| made.characters[c as usize];
    // In order of the characters: space (32), `A` (65), `a` (97).
    assert_eq!(
        at(' '),
        FontCharacter {
            start_u: 0,
            start_v: 1,
            u_size: 4,
            v_size: 16,
            texture_index: 0
        }
    );
    // 0 + 4 + 1 = 5; `A` fits (5 + 11 + 2 <= 32).
    assert_eq!(
        (at('A').start_u, at('A').start_v, at('A').u_size),
        (5, 1, 11)
    );
    // 17 + 5 + 2 = 24 <= 32.
    assert_eq!((at('a').start_u, at('a').u_size), (17, 5));
    // Characters not asked for are left empty.
    assert_eq!(at('B'), FontCharacter::default());
    // One page, 32 wide and 16 tall (the power of two at least 16).
    assert_eq!(made.pages.len(), 1);
    let page = &made.pages[0];
    assert_eq!(page.name, "F_PageA");
    assert!(!page.alpha);
    assert_eq!(page.image.format, TextureFormat::Rgba8);
    let level = &page.image.levels[0];
    assert_eq!((level.width, level.height), (32, 16));
    // Not anti-aliased: white and opaque, or nothing. `A`'s square covers
    // x 5+1..5+10 and the rows above the baseline (13): 13 - 9.6.
    let pixel = |x: usize, y: usize| &level.data[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
    assert_eq!(pixel(8, 10), [255; 4]);
    assert_eq!(pixel(8, 2), [0; 4]);
    assert_eq!(pixel(2, 10), [0; 4]);
    assert!(level.data.chunks(4).all(|p| p == [0; 4] || p == [255; 4]));
    // `a`'s bar (x 17.6 to 19.2) goes below the baseline.
    assert_eq!(pixel(18, 14), [255; 4]);
    assert_eq!(pixel(19, 14), [0; 4]);
}

#[test]
fn rows_and_pages_follow_on_when_full() {
    let (_dir, library) = library();
    let found = library.find("Test", 400, false).unwrap();
    // Characters below 256 in the range are ignored, and one with no dash
    // is from it to 0: nothing.
    let options = TrueTypeOptions {
        height: 12.0,
        u_size: 32,
        v_size: 32,
        unicode_range: "0041-0041,0410-0410,0411".into(),
        chars: "A".into(),
        ..Default::default()
    };
    let made = true_type_font("F", &found, &options).unwrap();
    assert!(made.is_remapped);
    let extra: Vec<_> = made.remap.iter().filter(|r| r.character >= 256).collect();
    assert_eq!(
        extra,
        [&RemappedCharacter {
            character: 0x410,
            glyph: 256
        }]
    );
    assert_eq!(made.remap.len(), 257);
    assert_eq!(
        made.remap[65],
        RemappedCharacter {
            character: 65,
            glyph: 65
        }
    );
    assert_eq!(made.characters.len(), 257);
    // Drawn as `А`, which is `A`'s glyph here.
    assert_eq!(made.characters[256].u_size, 11);
    // A range's characters missing from the map are drawn as spaces: a
    // map only has what the range adds.
    let options = TrueTypeOptions {
        unicode_range: "0412-0412".into(),
        ..options
    };
    let made = true_type_font("F", &found, &options).unwrap();
    assert_eq!(made.characters[256].u_size, 8);
}

#[test]
fn pages_are_added_when_a_row_goes_past_the_bottom() {
    let (_dir, library) = library();
    let found = library.find("Test", 400, false).unwrap();
    // A page of 16 holds one row of 16: `A` (11 wide), then `B` (6; 6 +
    // 12 + 2 > 16) on a row past the page, so on a new one. The factory
    // forgets the height of a page's first character (its row's height is
    // left 0), so `А`'s new row is at the same `Y`, over `B`.
    let options = TrueTypeOptions {
        height: 12.0,
        u_size: 16,
        v_size: 16,
        y_pad: 0,
        unicode_range: "0410-0410".into(),
        chars: "AB".into(),
        ..Default::default()
    };
    let made = true_type_font("Big", &found, &options).unwrap();
    let names: Vec<_> = made.pages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Big_PageA", "Big_PageB"]);
    let at = |i: usize| {
        let c = made.characters[i];
        (c.texture_index, c.start_u, c.start_v)
    };
    assert_eq!([at(65), at(66), at(256)], [(0, 0, 1), (1, 0, 1), (1, 0, 1)]);
    // A cell is no taller than what's left of the page.
    assert_eq!(made.characters[65].v_size, 15);
    // That page's height is only its last row's: 16.
    assert_eq!(made.pages[1].image.levels[0].height, 16);
    // A cell taller than the page starts one, as the row is past it: the
    // page before is empty (1 row), and its own is as tall as its row,
    // which is forgotten: 1 row too.
    let options = TrueTypeOptions {
        height: 24.0,
        u_size: 32,
        v_size: 16,
        chars: "A".into(),
        ..Default::default()
    };
    let made = true_type_font("Tall", &found, &options).unwrap();
    let heights: Vec<_> = made
        .pages
        .iter()
        .map(|p| p.image.levels[0].height)
        .collect();
    assert_eq!(heights, [1, 1]);
    assert_eq!(made.characters[65].v_size, 15);
    assert_eq!(page_name("F", 25), "F_PageZ");
    assert_eq!(page_name("F", 26), "F_PageBA");
    assert_eq!(page_name("F", 27), "F_PageBB");
}

#[test]
fn letters_with_no_other_case_are_remapped_to_the_one_there() {
    let (_dir, library) = library();
    let found = library.find("Test", 400, false).unwrap();
    let options = TrueTypeOptions {
        chars: "A1aBA".into(),
        ..Default::default()
    };
    let made = true_type_font("F", &found, &options).unwrap();
    assert!(made.is_remapped);
    let pairs: Vec<_> = made
        .remap
        .iter()
        .map(|r| (r.character as u8 as char, r.glyph as u8 as char))
        .collect();
    // `b` has no `b`: it's `B`'s. Setting `A` again keeps its place.
    assert_eq!(
        pairs,
        [('A', 'A'), ('1', '1'), ('a', 'a'), ('B', 'B'), ('b', 'B')]
    );
    // Every letter has its other case: no remap.
    let options = TrueTypeOptions {
        chars: "aA1".into(),
        ..Default::default()
    };
    assert!(!true_type_font("F", &found, &options).unwrap().is_remapped);
}

#[test]
fn anti_aliased_pages_have_alpha_and_shadows() {
    let (_dir, library) = library();
    let found = library.find("Test", 400, false).unwrap();
    let options = TrueTypeOptions {
        height: 12.0,
        u_size: 32,
        v_size: 32,
        anti_alias: true,
        drop_shadow_x: 1,
        drop_shadow_y: 1,
        chars: "A".into(),
        kerning: 3,
        ..Default::default()
    };
    let made = true_type_font("F", &found, &options).unwrap();
    assert_eq!(made.kerning, 3);
    let page = &made.pages[0];
    assert!(page.alpha);
    // The cell is one wider and taller for the shadow: 12 × 17, so the
    // page is 32 tall.
    let a = made.characters[usize::from(b'A')];
    assert_eq!((a.u_size, a.v_size), (12, 17));
    let level = &page.image.levels[0];
    assert_eq!(level.height, 32);
    let pixel = |x: usize, y: usize| &level.data[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
    // Inside: white, opaque; the shadow's edge, below and right of the
    // square: black with alpha.
    assert_eq!(pixel(4, 10), [255; 4]);
    let shadow = pixel(10, 13);
    assert_eq!(shadow[..3], [0, 0, 0]);
    assert!(shadow[3] > 0, "{shadow:?}");
    assert!(level.data.chunks(4).any(|p| p[0] > 0 && p[0] < 255));
    // Not anti-aliased, the shadow is white at half alpha.
    let options = TrueTypeOptions {
        anti_alias: false,
        ..options
    };
    let made = true_type_font("F", &found, &options).unwrap();
    let level = &made.pages[0].image.levels[0];
    let pixel = |x: usize, y: usize| &level.data[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
    assert_eq!(pixel(10, 13), [255, 255, 255, 0x7F]);
    // A shadow up or left isn't drawn.
    let options = TrueTypeOptions {
        drop_shadow_x: -1,
        drop_shadow_y: 0,
        ..options
    };
    let made = true_type_font("F", &found, &options).unwrap();
    let level = &made.pages[0].image.levels[0];
    assert!(level.data.chunks(4).all(|p| p == [0; 4] || p == [255; 4]));
    // Left and down, the right column's shadow is read from outside the
    // bitmap, where `GetPixel` gives `CLR_INVALID`: there's a shadow all
    // down it, below the first row.
    let options = TrueTypeOptions {
        drop_shadow_x: -1,
        drop_shadow_y: 1,
        ..options
    };
    let made = true_type_font("F", &found, &options).unwrap();
    let level = &made.pages[0].image.levels[0];
    let pixel = |x: usize, y: usize| &level.data[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
    assert_eq!(pixel(31, 0), [0; 4]);
    for y in 1..32 {
        assert_eq!(pixel(31, y), [255, 255, 255, 0x7F], "{y}");
    }
}

#[test]
fn pages_can_be_compressed_and_leant() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "Test.ttf", &Spec::default());
    write(
        dir.path(),
        "Plain.ttf",
        &Spec {
            family: "Plain",
            no_os2: true,
            ..Default::default()
        },
    );
    let library = FontLibrary::new(&[dir.path().to_path_buf()], &[]);
    let found = library.find("Test", 400, false).unwrap();
    let options = TrueTypeOptions {
        compression: 8,
        chars: "A".into(),
        ..Default::default()
    };
    let made = true_type_font("F", &found, &options).unwrap();
    let image = &made.pages[0].image;
    assert_eq!(image.format, TextureFormat::Dxt5);
    assert!(image.levels.len() > 1);
    // Without mipmaps: the same first level, alone.
    let options = TrueTypeOptions {
        mipmaps: false,
        ..options
    };
    let alone = &true_type_font("F", &found, &options).unwrap().pages[0].image;
    assert_eq!((alone.format, alone.levels.len()), (TextureFormat::Dxt5, 1));
    assert_eq!(alone.levels[0], image.levels[0]);
    // Other formats aren't compressed to.
    for compression in [0, -1, 300] {
        let options = TrueTypeOptions {
            compression,
            chars: "A".into(),
            ..Default::default()
        };
        let made = true_type_font("F", &found, &options).unwrap();
        assert_eq!(made.pages[0].image.format, TextureFormat::Rgba8);
    }
    // Leant: the top of `A` moves right.
    let options = TrueTypeOptions {
        height: 12.0,
        u_size: 32,
        v_size: 32,
        chars: "A".into(),
        ..Default::default()
    };
    let upright = true_type_font("F", &found, &options).unwrap();
    let leant_font = library.find("Test", 400, true).unwrap();
    assert!(leant_font.synthetic_italic);
    let leant = true_type_font("F", &leant_font, &options).unwrap();
    assert_ne!(upright.pages, leant.pages);
    // No OS/2 table: the ascent and descent are `hhea`'s, the same here.
    let plain = library.find("Plain", 400, false).unwrap();
    let made = true_type_font("F", &plain, &options).unwrap();
    assert_eq!(made.characters, upright.characters);
}

#[test]
fn all_256_are_drawn_without_chars() {
    let (_dir, library) = library();
    let found = library.find("Test", 400, false).unwrap();
    let options = TrueTypeOptions {
        height: 2.0,
        ..Default::default()
    };
    let made = true_type_font("F", &found, &options).unwrap();
    // Character 0 has a cell too, `.notdef`'s; `B` has no outline.
    assert!(made.characters[0].u_size > 0);
    assert!(made.characters[usize::from(b'B')].u_size > 0);
}

#[test]
fn control_characters_are_blank_cells() {
    let (_dir, library) = library();
    let found = library.find("Test", 400, false).unwrap();
    // `C` isn't in the font: it's drawn as `.notdef`, a box. The control
    // characters aren't in it either, but are drawn as nothing, in a cell
    // as wide as `.notdef`'s.
    for c in ['\u{1}', '\u{4}', '\u{1f}', '\u{7f}', '\u{80}', '\u{9f}'] {
        let options = TrueTypeOptions {
            chars: format!("C{c}"),
            height: 12.0,
            u_size: 32,
            v_size: 32,
            ..Default::default()
        };
        let made = true_type_font("F", &found, &options).unwrap();
        let (notdef, control) = (
            made.characters[usize::from(b'C')],
            made.characters[c as usize],
        );
        assert_eq!(control.u_size, notdef.u_size, "{c:?}");
        assert_eq!(control.v_size, notdef.v_size, "{c:?}");
        let level = &made.pages[0].image.levels[0];
        let alpha = |x: i32, y: i32| level.data[((y * level.width as i32 + x) * 4 + 3) as usize];
        let ink = |b: &FontCharacter| {
            (b.start_v..(b.start_v + b.v_size).min(level.height as i32))
                .any(|y| (b.start_u..b.start_u + b.u_size).any(|x| alpha(x, y) != 0))
        };
        assert!(ink(&notdef), "{c:?}");
        assert!(!ink(&control), "{c:?}");
    }
}

#[test]
fn what_the_factory_refuses() {
    let (_dir, library) = library();
    let found = library.find("Test", 400, false).unwrap();
    let error = |options: TrueTypeOptions| true_type_font("F", &found, &options).unwrap_err();
    assert_eq!(
        error(TrueTypeOptions {
            underline: true,
            ..Default::default()
        }),
        Unusable::Unsupported("Underline isn't supported yet".into())
    );
    for (u, v) in [(100, 256), (256, 0)] {
        assert!(matches!(
            error(TrueTypeOptions {
                u_size: u,
                v_size: v,
                ..Default::default()
            }),
            Unusable::Unsupported(m) if m.contains("powers of two")
        ));
    }
    // A file that isn't a font.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.ttf");
    std::fs::write(&path, font(&Spec::default())).unwrap();
    let library = FontLibrary::new(&[path.clone()], &[]);
    let found = library.find("Test", 400, false).unwrap();
    std::fs::write(&path, b"garbage").unwrap();
    let mut broken = found.clone();
    broken.bytes = std::sync::Arc::new(b"garbage".to_vec());
    assert!(matches!(
        true_type_font("F", &broken, &TrueTypeOptions::default()),
        Err(Unusable::Unsupported(_))
    ));
}

#[test]
fn collections_and_fonts_missing_names() {
    let dir = tempfile::tempdir().unwrap();
    let both = collection(&[
        font(&Spec {
            family: "First",
            ..Default::default()
        }),
        font(&Spec {
            family: "Second",
            // Its full name is its family's and style's.
            without: &[NameId::FULL_NAME],
            ..Default::default()
        }),
    ]);
    std::fs::write(dir.path().join("Both.ttc"), both).unwrap();
    // No family: not a face it can find.
    write(
        dir.path(),
        "Nameless.ttf",
        &Spec {
            family: "Nameless",
            without: &[NameId::FAMILY_NAME],
            ..Default::default()
        },
    );
    // An instance with no name isn't one.
    write(
        dir.path(),
        "Var.ttf",
        &Spec {
            family: "Var",
            instances: &[("Bold", 700.0)],
            without: &[NameId::new(257)],
            ..Default::default()
        },
    );
    let library = FontLibrary::new(&[dir.path().to_path_buf()], &[]);
    let options = TrueTypeOptions {
        chars: "A".into(),
        ..Default::default()
    };
    for name in ["First", "Second", "Second Regular"] {
        let found = library.find(name, 400, false).unwrap();
        let made = true_type_font("F", &found, &options).unwrap();
        assert_eq!(made.characters[65].u_size, 15, "{name}");
    }
    assert!(library.find("Nameless", 400, false).is_err());
    assert!(library.find("Var Bold", 700, false).is_err());
    assert!(library.find("Var", 700, false).is_ok());
}

#[test]
fn glyphs_without_outlines_take_their_advance_from_the_metrics() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "Test.ttf", &Spec::default());
    write(
        dir.path(),
        "Hollow.ttf",
        &Spec {
            family: "Hollow",
            no_outlines: true,
            ..Default::default()
        },
    );
    let library = FontLibrary::new(&[dir.path().to_path_buf()], &[]);
    // `Z` is glyph 9 of 5: no outline, and no advance.
    let options = TrueTypeOptions {
        chars: "Z".into(),
        ..Default::default()
    };
    let found = library.find("Test", 400, false).unwrap();
    let made = true_type_font("F", &found, &options).unwrap();
    assert_eq!(made.characters[usize::from(b'Z')].u_size, 0);
    // A font with no outlines draws nothing, with no advances.
    let hollow = library.find("Hollow", 400, false).unwrap();
    let made = true_type_font("F", &hollow, &options).unwrap();
    assert_eq!(made.characters[usize::from(b'Z')].u_size, 0);
    // One whose hinting program fails can't be drawn.
    write(
        dir.path(),
        "Bad.ttf",
        &Spec {
            family: "Bad",
            bad_hints: true,
            ..Default::default()
        },
    );
    let library = FontLibrary::new(&[dir.path().to_path_buf()], &[]);
    let bad = library.find("Bad", 400, false).unwrap();
    assert!(matches!(
        true_type_font("F", &bad, &options),
        Err(Unusable::Unsupported(m)) if m.contains("Bad.ttf")
    ));
}

#[test]
fn unicode_ranges_skip_what_isnt_hex_a_dash_or_a_comma() {
    let (_dir, library) = library();
    let found = library.find("Test", 400, false).unwrap();
    // An en dash, and a character past 16 bits (two surrogates), are
    // skipped: "0410–0411" is 0x4100411, past 16 bits, so nothing.
    let options = TrueTypeOptions {
        unicode_range: "0410\u{2013}0411,\u{1F600}0412-0412".into(),
        ..Default::default()
    };
    let made = true_type_font("F", &found, &options).unwrap();
    let extra: Vec<_> = made
        .remap
        .iter()
        .filter(|r| r.character >= 256)
        .map(|r| r.character)
        .collect();
    assert_eq!(extra, [0x412]);
}

#[test]
fn characters_from_files_follow_on_with_the_ranges() {
    let (_dir, library) = library();
    let found = library.find("Test", 400, false).unwrap();
    let extra = |options: &TrueTypeOptions| -> Vec<u16> {
        let made = true_type_font("F", &found, options).unwrap();
        assert!(made.is_remapped);
        made.remap
            .iter()
            .filter(|r| r.character >= 256)
            .map(|r| r.character)
            .collect()
    };
    // The files' characters below 256 add nothing; the rest join the
    // range's, in order.
    let options = TrueTypeOptions {
        path: "Text".into(),
        wildcard: "*.txt".into(),
        file_text: vec![0x41, 0x413, 0x410, 0x413],
        unicode_range: "0411-0411".into(),
        ..Default::default()
    };
    assert_eq!(extra(&options), [0x410, 0x411, 0x413]);
    // Without both `Path` and `Wildcard` the text is ignored.
    let options = TrueTypeOptions {
        wildcard: String::new(),
        ..options
    };
    assert_eq!(extra(&options), [0x411]);
    // Files with no characters past 255 still remap the font.
    let options = TrueTypeOptions {
        path: "Text".into(),
        wildcard: "*.txt".into(),
        file_text: vec![0x41],
        ..Default::default()
    };
    assert_eq!(extra(&options), Vec::<u16>::new());
}

#[test]
fn files_are_read_as_app_load_file_to_string_reads_them() {
    assert_eq!(
        load_file_to_string(&[0xff, 0xfe, 0x10, 0x04, 0x41, 0x00]),
        [0x410, 0x41]
    );
    assert_eq!(load_file_to_string(&[0xfe, 0xff, 0x04, 0x10]), [0x410]);
    // An odd size, or no mark, is a byte for each character.
    assert_eq!(load_file_to_string(&[0xff, 0xfe, 0x41]), [0xff, 0xfe, 0x41]);
    assert_eq!(load_file_to_string(b"Ab"), [0x41, 0x62]);
}

#[test]
fn system_folders_come_from_the_environment() {
    let env = |vars: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            vars.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| PathBuf::from(v))
        }
    };
    let folders = FontLibrary::system_folders_with(env(&[("HOME", "/home/u")]));
    let with_data =
        FontLibrary::system_folders_with(env(&[("HOME", "/home/u"), ("XDG_DATA_HOME", "/data")]));
    let none = FontLibrary::system_folders_with(env(&[]));
    if cfg!(not(any(windows, target_os = "macos"))) {
        assert_eq!(
            folders,
            [
                PathBuf::from("/usr/share/fonts"),
                PathBuf::from("/usr/local/share/fonts"),
                Path::new("/home/u")
                    .join(".local")
                    .join("share")
                    .join("fonts"),
                Path::new("/home/u").join(".fonts"),
            ]
        );
        assert_eq!(with_data[2], Path::new("/data").join("fonts"));
        assert_eq!(none.len(), 2);
    }
}

#[test]
fn nothing_is_drawn_above_a_characters_box() {
    let (_dir, library) = library();
    let found = library.find("Test", 400, false).unwrap();
    // A cell is 16 tall, its baseline 13 down. `A` (11 wide) fills the
    // first row; `T` (5 wide) starts the next, its cell at 17 and its box
    // at 18. `T` reaches 16 above its baseline, 3 above its cell, where
    // GDI would draw it into the bottom of `A`'s box (1 to 16).
    let options = TrueTypeOptions {
        chars: "AT".into(),
        height: 12.0,
        u_size: 16,
        v_size: 64,
        anti_alias: true,
        ..Default::default()
    };
    let made = true_type_font("F", &found, &options).unwrap();
    let (a, t) = (
        made.characters[usize::from(b'A')],
        made.characters[usize::from(b'T')],
    );
    assert_eq!((a.start_v, a.v_size, t.start_v), (1, 16, 18));
    let level = &made.pages[0].image.levels[0];
    let alpha = |x: usize, y: usize| level.data[(y * 16 + x) * 4 + 3];
    // Below `A` (which ends at its baseline) and above `T`'s box: nothing.
    for y in 14..18 {
        assert!((0..16).all(|x| alpha(x, y) == 0), "row {y}");
    }
    // `T` is drawn from the top of its box.
    assert!((0..16).any(|x| alpha(x, 18) == 255));
}

#[test]
fn below_the_bitmap_a_page_is_what_getpixel_gives_there() {
    let (_dir, library) = library();
    let found = library.find("Test", 400, false).unwrap();
    // A row as high as `VSize` (16) makes a page of 32, its bottom past
    // GDI's 16-high bitmap, where `GetPixel`'s `CLR_INVALID` is white.
    let options = TrueTypeOptions {
        chars: "Aa".into(),
        height: 12.0,
        u_size: 16,
        v_size: 16,
        anti_alias: true,
        ..Default::default()
    };
    let made = true_type_font("F", &found, &options).unwrap();
    let page = &made.pages[0];
    let level = &page.image.levels[0];
    assert_eq!((level.width, level.height), (16, 32));
    let last = level.data.len() - 4;
    assert_eq!(level.data[last..], [0xFF, 0xFF, 0xFF, 0xFF]);
}
