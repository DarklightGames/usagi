//! Fonts made for tests: a few glyphs, with the names, weights and
//! tables a test asks for. Included by `usagi-io`'s and
//! `usagi-compiler`'s tests.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use kurbo::{BezPath, Rect, Shape};
use write_fonts::FontBuilder;
use write_fonts::tables::cmap::Cmap;
use write_fonts::tables::fvar::{AxisInstanceArrays, Fvar, InstanceRecord, VariationAxisRecord};
use write_fonts::tables::glyf::{GlyfLocaBuilder, SimpleGlyph};
use write_fonts::tables::head::Head;
use write_fonts::tables::hhea::Hhea;
use write_fonts::tables::hmtx::{Hmtx, LongMetric};
use write_fonts::tables::maxp::Maxp;
use write_fonts::tables::name::{Name, NameRecord};
use write_fonts::tables::os2::{Os2, SelectionFlags};
use write_fonts::tables::post::Post;
use write_fonts::types::{Fixed, GlyphId, NameId, Tag};

/// What a test font is called, and how it's made.
pub struct Spec<'a> {
    pub family: &'a str,
    pub subfamily: &'a str,
    pub weight: u16,
    pub italic: bool,
    /// Named instances of a `wght` axis: their subfamily names and weights.
    pub instances: &'a [(&'a str, f64)],
    /// With no OS/2 table (its ascent and descent from `hhea`).
    pub no_os2: bool,
    /// Names left out of the name table.
    pub without: &'a [NameId],
    /// With no outlines (no `glyf` or `loca`).
    pub no_outlines: bool,
    /// With CFF outlines whose Private DICT is past the table's end, so
    /// they can't be hinted.
    pub bad_hints: bool,
}

impl Default for Spec<'_> {
    fn default() -> Self {
        Spec {
            family: "Test",
            subfamily: "Regular",
            weight: 400,
            italic: false,
            instances: &[],
            no_os2: false,
            without: &[],
            no_outlines: false,
            bad_hints: false,
        }
    }
}

/// A font of 1,000 units to the em, ascent 800 and descent 200, with
/// glyphs: `.notdef` (a box, 500 wide), `A` (a square of 600, 700 wide),
/// `a` (a narrow bar, 300 wide), space (nothing, 250 wide), `B` (no
/// outline, 400 wide), and `T` (a bar up to 1,000, past the ascent, 300
/// wide).
pub fn font(spec: &Spec) -> Vec<u8> {
    let square = |r: Rect| -> SimpleGlyph {
        let mut path = BezPath::new();
        for el in r.path_elements(0.1) {
            path.push(el);
        }
        SimpleGlyph::from_bezpath(&path).unwrap()
    };
    let mut glyf = GlyfLocaBuilder::new();
    glyf.add_glyph(&square(Rect::new(50.0, 0.0, 450.0, 700.0)))
        .unwrap();
    glyf.add_glyph(&square(Rect::new(50.0, 0.0, 650.0, 600.0)))
        .unwrap();
    glyf.add_glyph(&square(Rect::new(100.0, -150.0, 200.0, 500.0)))
        .unwrap();
    glyf.add_glyph(&write_fonts::tables::glyf::Glyph::Empty)
        .unwrap();
    glyf.add_glyph(&write_fonts::tables::glyf::Glyph::Empty)
        .unwrap();
    glyf.add_glyph(&square(Rect::new(100.0, 0.0, 200.0, 1000.0)))
        .unwrap();
    let (glyf, loca, format) = glyf.build();
    let advances = [500u16, 700, 300, 250, 400, 300];
    let hmtx = Hmtx::new(
        advances
            .iter()
            .map(|&advance| LongMetric {
                advance,
                side_bearing: 50,
            })
            .collect(),
        Vec::new(),
    );
    let cmap = Cmap::from_mappings([
        ('A', GlyphId::new(1)),
        ('a', GlyphId::new(2)),
        (' ', GlyphId::new(3)),
        ('B', GlyphId::new(4)),
        ('T', GlyphId::new(5)),
        ('\u{0410}', GlyphId::new(1)),
        // A glyph the font doesn't have.
        ('Z', GlyphId::new(9)),
    ])
    .unwrap();
    let head = Head {
        units_per_em: 1000,
        index_to_loc_format: format as i16,
        ..Default::default()
    };
    let hhea = Hhea {
        ascender: 800.into(),
        descender: (-200).into(),
        number_of_h_metrics: 6,
        ..Default::default()
    };
    let mut names = vec![
        (NameId::FAMILY_NAME, spec.family.to_string()),
        (NameId::SUBFAMILY_NAME, spec.subfamily.to_string()),
        (
            NameId::FULL_NAME,
            format!("{} {}", spec.family, spec.subfamily),
        ),
    ];
    let mut builder = FontBuilder::new();
    if !spec.instances.is_empty() {
        names.push((NameId::new(256), "Weight".to_string()));
        let instances = spec
            .instances
            .iter()
            .enumerate()
            .map(|(i, (name, weight))| {
                names.push((NameId::new(257 + i as u16), name.to_string()));
                InstanceRecord {
                    subfamily_name_id: NameId::new(257 + i as u16),
                    flags: 0,
                    coordinates: vec![Fixed::from_f64(*weight)],
                    post_script_name_id: None,
                }
            })
            .collect();
        let axis = VariationAxisRecord {
            axis_tag: Tag::new(b"wght"),
            min_value: Fixed::from_f64(100.0),
            default_value: Fixed::from_f64(400.0),
            max_value: Fixed::from_f64(900.0),
            flags: 0,
            axis_name_id: NameId::new(256),
        };
        let fvar = Fvar::new(AxisInstanceArrays::new(vec![axis], instances));
        builder.add_table(&fvar).unwrap();
    }
    let name = Name::new(
        names
            .into_iter()
            .filter(|(id, _)| !spec.without.contains(id))
            .map(|(id, string)| NameRecord::new(3, 1, 0x409, id, string.into()))
            .collect(),
    );
    if !spec.no_os2 {
        let os2 = Os2 {
            us_weight_class: spec.weight,
            fs_selection: if spec.italic {
                SelectionFlags::ITALIC
            } else {
                SelectionFlags::REGULAR
            },
            us_win_ascent: 800,
            us_win_descent: 200,
            ..Default::default()
        };
        builder.add_table(&os2).unwrap();
    }
    builder
        .add_table(&head)
        .unwrap()
        .add_table(&hhea)
        .unwrap()
        .add_table(&Maxp::new(6))
        .unwrap()
        .add_table(&hmtx)
        .unwrap()
        .add_table(&cmap)
        .unwrap()
        .add_table(&name)
        .unwrap()
        .add_table(&Post::default())
        .unwrap();
    if spec.bad_hints {
        builder.add_raw(Tag::new(b"CFF "), bad_cff());
    } else if !spec.no_outlines {
        builder.add_table(&glyf).unwrap().add_table(&loca).unwrap();
    }
    builder.build()
}

/// A CFF table of one glyph (`endchar`) whose Private DICT is past its
/// end.
pub fn bad_cff() -> Vec<u8> {
    let int = |v: i32| [vec![29], v.to_be_bytes().to_vec()].concat();
    // Header, then the Name INDEX ("A").
    let mut cff = vec![1, 0, 4, 1, 0, 1, 1, 1, 2, b'A'];
    // The Top DICT: CharStrings at 36, Private (10 bytes at 60000).
    let dict = [int(36), vec![17], int(10), int(60000), vec![18]].concat();
    cff.extend([0, 1, 1, 1, 1 + dict.len() as u8]);
    cff.extend(dict);
    // The String and Global Subr INDEXes, empty; the CharStrings INDEX.
    cff.extend([0, 0, 0, 0]);
    assert_eq!(cff.len(), 36);
    cff.extend([0, 1, 1, 1, 2, 14]);
    cff
}

/// `fonts` as a collection (`.ttc`): a header, and each font with its
/// tables' offsets moved past what's before it.
pub fn collection(fonts: &[Vec<u8>]) -> Vec<u8> {
    let header = 12 + 4 * fonts.len();
    let mut out = b"ttcf".to_vec();
    out.extend(0x0001_0000u32.to_be_bytes());
    out.extend((fonts.len() as u32).to_be_bytes());
    let mut at = header;
    let mut bodies = Vec::new();
    for font in fonts {
        out.extend((at as u32).to_be_bytes());
        let mut font = font.clone();
        let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
        for t in 0..tables {
            let o = 12 + 16 * t + 8;
            let offset = u32::from_be_bytes(font[o..o + 4].try_into().unwrap()) as usize + at;
            font[o..o + 4].copy_from_slice(&(offset as u32).to_be_bytes());
        }
        at += font.len();
        bodies.push(font);
    }
    out.extend(bodies.concat());
    out
}

pub fn write(dir: &Path, file: &str, spec: &Spec) -> PathBuf {
    let path = dir.join(file);
    std::fs::write(&path, font(spec)).unwrap();
    path
}
