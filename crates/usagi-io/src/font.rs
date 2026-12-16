//! UnrealEd's TrueType font factory (`UTrueTypeFontFactory`,
//! `Editor/Src/TTFontImport.cpp`): a font's characters drawn onto pages of
//! textures, laid out as the factory lays them out.
//!
//! The factory asks Windows' GDI for the font by name and draws with it;
//! here the font is found in folders ([`FontLibrary`]) and drawn with
//! skrifa (outlines, hinting) and zeno (coverage), so the same font file
//! gives the same pages on any system, and not GDI's pixels.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use skrifa::instance::{Location, Size};
use skrifa::outline::{DrawSettings, HintingInstance, HintingOptions, OutlinePen, Target};
use skrifa::raw::{FileRef, FontRef, TableProvider};
use skrifa::string::StringId;
use skrifa::{GlyphId, MetadataProvider};
use usagi_pkg::{FontCharacter, RemappedCharacter, TextureFormat};

use crate::{Image, Level, Unusable};

/// The pixels per inch the factory's sizes are in: `LOGPIXELSY` of a
/// screen at Windows' usual setting. A font's `Height` is in points, so its
/// size in pixels is `Height * 96 / 72`.
pub const PIXELS_PER_INCH: f32 = 96.0;

/// How much a synthesized italic leans: `x` moves by this much of `y`
/// (FreeType's `FT_GlyphSlot_Oblique`, 12°). GDI's own slant isn't
/// documented.
pub const OBLIQUE: f32 = 0.2126;

/// `FW_NORMAL` (`wingdi.h`): the weight of a font that asks for none.
const FW_NORMAL: i32 = 400;

/// The factory's properties (`UTrueTypeFontFactory::StaticConstructor`),
/// with its defaults. They're declared in C++ only, so they're written
/// here, as the factory declares them.
#[derive(Debug, Clone, PartialEq)]
pub struct TrueTypeOptions {
    pub font_name: String,
    /// In points.
    pub height: f32,
    pub u_size: i32,
    pub v_size: i32,
    pub x_pad: i32,
    pub y_pad: i32,
    /// Read, and unused by the factory.
    pub count: i32,
    /// Read, and unused by the factory.
    pub gamma: f32,
    pub anti_alias: bool,
    /// Characters below 256 to draw; all of them if empty.
    pub chars: String,
    /// Ranges of characters from 256 to draw, in hexadecimal: `0400-052F,2100-214F`.
    pub unicode_range: String,
    /// With `Wildcard`, the folder of the files whose characters are drawn.
    pub path: String,
    pub wildcard: String,
    /// The text of the files `Path` and `Wildcard` name, as
    /// [`load_file_to_string`] reads each; the caller finds and reads them.
    pub file_text: Vec<u16>,
    /// The weight, as GDI's (`FW_BOLD` is 700).
    pub style: i32,
    pub italic: bool,
    pub underline: bool,
    pub kerning: i32,
    pub drop_shadow_x: i32,
    pub drop_shadow_y: i32,
    pub extend_box_top: i32,
    pub extend_box_bottom: i32,
    pub extend_box_right: i32,
    pub extend_box_left: i32,
    /// The pages' format, as the engine's `ETextureFormat` numbers it.
    pub compression: i32,
    /// Whether pages compressed to DXT get mipmaps, as UCC's always do.
    /// usagi's own property (`Mipmaps=False`), which UCC ignores: text is
    /// drawn at its size, so the mipmaps are a third more data that's
    /// barely sampled (see `docs/UCC_DIFFERENCES.md`).
    pub mipmaps: bool,
}

impl Default for TrueTypeOptions {
    fn default() -> Self {
        TrueTypeOptions {
            font_name: "MS Sans Serif".to_string(),
            height: 16.0,
            u_size: 256,
            v_size: 256,
            x_pad: 1,
            y_pad: 1,
            count: 256,
            gamma: 0.7,
            anti_alias: false,
            chars: String::new(),
            unicode_range: String::new(),
            path: String::new(),
            wildcard: String::new(),
            file_text: Vec::new(),
            style: FW_NORMAL,
            italic: false,
            underline: false,
            kerning: 0,
            drop_shadow_x: 0,
            drop_shadow_y: 0,
            extend_box_top: 0,
            extend_box_bottom: 0,
            extend_box_right: 0,
            extend_box_left: 0,
            // `TEXF_RGBA8` (`Engine/Inc/UnRenderResource.h`).
            compression: 5,
            mipmaps: true,
        }
    }
}

/// The type of each of the factory's properties, as `ImportText` reads it.
enum Kind {
    Int(fn(&mut TrueTypeOptions) -> &mut i32),
    Float(fn(&mut TrueTypeOptions) -> &mut f32),
    Bool(fn(&mut TrueTypeOptions) -> &mut bool),
    Str(fn(&mut TrueTypeOptions) -> &mut String),
}

/// The factory's properties by name, in the order it declares them.
const PROPERTIES: [(&str, Kind); 23] = [
    ("Style", Kind::Int(|o| &mut o.style)),
    ("Italic", Kind::Bool(|o| &mut o.italic)),
    ("Underline", Kind::Bool(|o| &mut o.underline)),
    ("FontName", Kind::Str(|o| &mut o.font_name)),
    ("Height", Kind::Float(|o| &mut o.height)),
    ("USize", Kind::Int(|o| &mut o.u_size)),
    ("VSize", Kind::Int(|o| &mut o.v_size)),
    ("XPad", Kind::Int(|o| &mut o.x_pad)),
    ("YPad", Kind::Int(|o| &mut o.y_pad)),
    ("Count", Kind::Int(|o| &mut o.count)),
    ("Gamma", Kind::Float(|o| &mut o.gamma)),
    ("Chars", Kind::Str(|o| &mut o.chars)),
    ("AntiAlias", Kind::Bool(|o| &mut o.anti_alias)),
    ("UnicodeRange", Kind::Str(|o| &mut o.unicode_range)),
    ("Path", Kind::Str(|o| &mut o.path)),
    ("Wildcard", Kind::Str(|o| &mut o.wildcard)),
    ("Kerning", Kind::Int(|o| &mut o.kerning)),
    ("DropShadowX", Kind::Int(|o| &mut o.drop_shadow_x)),
    ("DropShadowY", Kind::Int(|o| &mut o.drop_shadow_y)),
    ("ExtendBoxTop", Kind::Int(|o| &mut o.extend_box_top)),
    ("ExtendBoxBottom", Kind::Int(|o| &mut o.extend_box_bottom)),
    ("ExtendBoxRight", Kind::Int(|o| &mut o.extend_box_right)),
    ("ExtendBoxLeft", Kind::Int(|o| &mut o.extend_box_left)),
];

impl TrueTypeOptions {
    /// The names of the properties, for finding them in a command (`Name=`).
    pub fn property_names() -> impl Iterator<Item = &'static str> {
        PROPERTIES
            .iter()
            .map(|(name, _)| *name)
            .chain(["Compression", "Mipmaps"])
    }

    /// Sets property `name` (any case) from `text`, as its type's
    /// `ImportText` does (`Core/Src/UnProp.cpp`): an int only from text
    /// that starts with `-` or a digit, a bool from `1`, `True`, `0` or
    /// `False` in any case, a float as `atof` reads it, a string as it is.
    /// Text it doesn't take leaves the value as it was.
    pub fn import_text(&mut self, name: &str, text: &str) {
        if name.eq_ignore_ascii_case("Compression") {
            Kind::Int(|o| &mut o.compression).import(self, text);
            return;
        }
        if name.eq_ignore_ascii_case("Mipmaps") {
            Kind::Bool(|o| &mut o.mipmaps).import(self, text);
            return;
        }
        if let Some((_, kind)) = PROPERTIES
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
        {
            kind.import(self, text);
        }
    }
}

impl Kind {
    fn import(&self, options: &mut TrueTypeOptions, text: &str) {
        match self {
            Kind::Int(field) => {
                if text.starts_with(|c: char| c == '-' || c.is_ascii_digit()) {
                    *field(options) = atoi(text);
                }
            }
            Kind::Float(field) => *field(options) = atof(text),
            Kind::Bool(field) => {
                // `ReadToken`: up to a space, or a quoted string.
                let token = text.trim_matches('"');
                let token = token.split([' ', '\t']).next().unwrap_or_default();
                if ["1", "True"].iter().any(|t| token.eq_ignore_ascii_case(t)) {
                    *field(options) = true;
                } else if ["0", "False"].iter().any(|t| token.eq_ignore_ascii_case(t)) {
                    *field(options) = false;
                }
            }
            Kind::Str(field) => *field(options) = text.to_string(),
        }
    }
}

/// `appAtoi` of text that starts with `-` or a digit (as `ImportText`
/// gives it): the number, wrapping as a C compiler's does.
fn atoi(s: &str) -> i32 {
    let (negative, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let value = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i32, |n, d| {
            n.wrapping_mul(10).wrapping_add(i32::from(d - b'0'))
        });
    if negative {
        value.wrapping_neg()
    } else {
        value
    }
}

/// `appAtof` (`atof`): the longest number at the start, after spaces; 0
/// if there's none.
fn atof(s: &str) -> f32 {
    let s = s.trim_start_matches([' ', '\t']);
    let bytes = s.as_bytes();
    let mut end = 0;
    if matches!(bytes.first(), Some(b'-' | b'+')) {
        end = 1;
    }
    let digits = |from: usize| {
        from + bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let whole = digits(end);
    end = whole;
    if bytes.get(end) == Some(&b'.') {
        end = digits(end + 1);
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let mut exponent = end + 1;
        if matches!(bytes.get(exponent), Some(b'-' | b'+')) {
            exponent += 1;
        }
        let after = digits(exponent);
        if after > exponent {
            end = after;
        }
    }
    s[..end].parse().unwrap_or(0.0)
}

/// A face that a [`FontLibrary`] can give: a font in a file (one of a
/// collection), or one of a variable font's named instances.
#[derive(Debug, Clone)]
struct Face {
    path: PathBuf,
    index: u32,
    /// The named instance, in a variable font.
    instance: Option<usize>,
    /// The family GDI lists it under (`Bahnschrift SemiCondensed`).
    family: String,
    /// Its full names (`Bahnschrift Bold SemiCondensed`).
    full: Vec<String>,
    weight: i32,
    italic: bool,
}

/// Fonts found in folders, to be asked for by name as the factory asks
/// GDI for them.
#[derive(Debug, Clone, Default)]
pub struct FontLibrary {
    /// Those from the files and folders the project names, which are asked
    /// first.
    configured: Vec<Face>,
    /// Those installed on the system.
    installed: Vec<Face>,
    /// Where they were looked for, for a message.
    searched: Vec<PathBuf>,
    /// The files [`FontLibrary::find`] has read, by path: a font is asked
    /// for once for each of its sizes, and a collection's file can be
    /// large (Source Han Sans's is 117 MB).
    files: Arc<Mutex<HashMap<PathBuf, Arc<Vec<u8>>>>>,
}

/// A font the library found for a name: its file, and how to draw it.
#[derive(Debug, Clone)]
pub struct FoundFont {
    pub path: PathBuf,
    pub bytes: Arc<Vec<u8>>,
    index: u32,
    instance: Option<usize>,
    /// Asked for italic, and not italic: leant ([`OBLIQUE`]), as GDI
    /// leans it.
    pub synthetic_italic: bool,
}

/// The font files (`.ttf`, `.otf`, `.ttc`, `.otc`) in `path`, a file or a
/// folder (and those in it), sorted.
fn font_files(path: &Path, files: &mut Vec<PathBuf>) {
    if path.is_dir() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        entries.sort();
        for entry in entries {
            font_files(&entry, files);
        }
    } else if path.extension().is_some_and(|e| {
        ["ttf", "otf", "ttc", "otc"]
            .iter()
            .any(|x| e.eq_ignore_ascii_case(x))
    }) {
        files.push(path.to_path_buf());
    }
}

/// A name of the font's, in English if it has one.
fn string(font: &FontRef, id: StringId) -> Option<String> {
    let name = font.localized_strings(id).english_or_first()?;
    Some(name.chars().collect())
}

/// The words of a style that GDI keeps out of a family's name: a family
/// is regular, bold, italic and bold italic of one name.
fn without_ribbi(style: &str) -> String {
    style
        .split_whitespace()
        .filter(|w| {
            !["Regular", "Bold", "Italic", "Oblique"]
                .iter()
                .any(|r| w.eq_ignore_ascii_case(r))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn joined(family: &str, rest: &str) -> String {
    if rest.is_empty() {
        family.to_string()
    } else {
        format!("{family} {rest}")
    }
}

/// The faces in a file.
fn faces_of(path: &Path, bytes: &[u8]) -> Vec<Face> {
    let fonts: Vec<(u32, FontRef)> = match FileRef::new(bytes) {
        Ok(FileRef::Font(font)) => vec![(0, font)],
        Ok(FileRef::Collection(collection)) => (0..collection.len())
            .filter_map(|i| collection.get(i).ok().map(|font| (i, font)))
            .collect(),
        Err(_) => Vec::new(),
    };
    let mut faces = Vec::new();
    for (index, font) in fonts {
        let Some(family) = string(&font, StringId::FAMILY_NAME) else {
            continue;
        };
        let typographic =
            string(&font, StringId::TYPOGRAPHIC_FAMILY_NAME).unwrap_or(family.clone());
        let subfamily = string(&font, StringId::SUBFAMILY_NAME).unwrap_or_default();
        let os2 = font.os2().ok();
        let italic = os2
            .as_ref()
            .is_some_and(|os2| os2.fs_selection().bits() & 1 != 0);
        let weight = os2
            .as_ref()
            .map_or(FW_NORMAL, |os2| i32::from(os2.us_weight_class()));
        let full =
            string(&font, StringId::FULL_NAME).unwrap_or_else(|| joined(&family, &subfamily));
        faces.push(Face {
            path: path.to_path_buf(),
            index,
            instance: None,
            family,
            full: vec![full, joined(&typographic, &subfamily)],
            weight,
            italic,
        });
        let wght = font
            .axes()
            .iter()
            .position(|a| a.tag() == skrifa::Tag::new(b"wght"));
        for (i, instance) in font.named_instances().iter().enumerate() {
            let Some(style) = string(&font, instance.subfamily_name_id()) else {
                continue;
            };
            let weight = wght
                .and_then(|w| instance.user_coords().nth(w))
                .map_or(FW_NORMAL, |w| w.round() as i32);
            let italic = style
                .split_whitespace()
                .any(|w| w.eq_ignore_ascii_case("Italic") || w.eq_ignore_ascii_case("Oblique"));
            faces.push(Face {
                path: path.to_path_buf(),
                index,
                instance: Some(i),
                family: joined(&typographic, &without_ribbi(&style)),
                full: vec![joined(&typographic, &style)],
                weight,
                italic,
            });
        }
    }
    faces
}

impl FontLibrary {
    /// The fonts in `configured` (files, or folders of them, asked first)
    /// and in `installed` (the system's folders, as
    /// [`FontLibrary::system_folders`] gives them).
    pub fn new(configured: &[PathBuf], installed: &[PathBuf]) -> FontLibrary {
        let read = |paths: &[PathBuf]| {
            let mut files = Vec::new();
            for path in paths {
                font_files(path, &mut files);
            }
            files
                .iter()
                .flat_map(|file| {
                    std::fs::read(file)
                        .map(|bytes| faces_of(file, &bytes))
                        .unwrap_or_default()
                })
                .collect()
        };
        FontLibrary {
            configured: read(configured),
            installed: read(installed),
            searched: configured.iter().chain(installed).cloned().collect(),
            files: Arc::default(),
        }
    }

    /// The folders the system's fonts are installed in, those of the user's
    /// own included, from the environment.
    pub fn system_folders() -> Vec<PathBuf> {
        Self::system_folders_with(|name| std::env::var_os(name).map(PathBuf::from))
    }

    /// [`FontLibrary::system_folders`], with `env` giving the environment's
    /// variables.
    pub fn system_folders_with(env: impl Fn(&str) -> Option<PathBuf>) -> Vec<PathBuf> {
        let mut folders = Vec::new();
        #[cfg(windows)]
        {
            folders.extend(env("WINDIR").map(|w| w.join("Fonts")));
            folders.extend(
                env("LOCALAPPDATA").map(|l| l.join("Microsoft").join("Windows").join("Fonts")),
            );
        }
        #[cfg(target_os = "macos")]
        {
            folders.push(PathBuf::from("/System/Library/Fonts"));
            folders.push(PathBuf::from("/Library/Fonts"));
            folders.extend(env("HOME").map(|h| h.join("Library").join("Fonts")));
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            folders.push(PathBuf::from("/usr/share/fonts"));
            folders.push(PathBuf::from("/usr/local/share/fonts"));
            let data = env("XDG_DATA_HOME")
                .or_else(|| env("HOME").map(|h| h.join(".local").join("share")));
            folders.extend(data.map(|d| d.join("fonts")));
            folders.extend(env("HOME").map(|h| h.join(".fonts")));
        }
        folders
    }

    /// The font for `name` (in any case), as GDI's `CreateFont` picks one:
    /// of a family of that name, the face nearest `weight` and `italic`;
    /// else a face whose full name it is. The configured fonts are asked
    /// before those installed. One asked for italic that isn't is leant.
    ///
    /// # Errors
    ///
    /// When no font has the name, or its file can't be read.
    pub fn find(&self, name: &str, weight: i32, italic: bool) -> Result<FoundFont, String> {
        let weight = if weight == 0 { FW_NORMAL } else { weight };
        let nearest = |faces: &[&Face]| {
            faces
                .iter()
                .min_by_key(|f| ((f.italic != italic) as i32, (f.weight - weight).abs()))
                .map(|f| (*f).clone())
        };
        let face = [&self.configured, &self.installed]
            .into_iter()
            .find_map(|faces| {
                let family: Vec<&Face> = faces
                    .iter()
                    .filter(|f| f.family.eq_ignore_ascii_case(name))
                    .collect();
                let full: Vec<&Face> = faces
                    .iter()
                    .filter(|f| f.full.iter().any(|n| n.eq_ignore_ascii_case(name)))
                    .collect();
                nearest(&family).or_else(|| nearest(&full))
            });
        let Some(face) = face else {
            let searched: Vec<String> = self
                .searched
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            return Err(format!(
                "there's no font \"{name}\" in {}",
                if searched.is_empty() {
                    "no folders".to_string()
                } else {
                    searched.join(", ")
                }
            ));
        };
        let bytes = self.read(&face.path)?;
        Ok(FoundFont {
            path: face.path,
            bytes,
            index: face.index,
            instance: face.instance,
            synthetic_italic: italic && !face.italic,
        })
    }

    /// The bytes of font file `path`, read the first time they're asked for.
    fn read(&self, path: &Path) -> Result<Arc<Vec<u8>>, String> {
        let mut files = self.files.lock().expect("the font files");
        if let Some(bytes) = files.get(path) {
            return Ok(Arc::clone(bytes));
        }
        let bytes = Arc::new(std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?);
        files.insert(path.to_path_buf(), Arc::clone(&bytes));
        Ok(bytes)
    }
}

/// A font the factory made: its characters, and the pages they're on.
#[derive(Debug, Clone, PartialEq)]
pub struct TrueTypeFont {
    /// `FFontCharacter`s: where each is on which page.
    pub characters: Vec<FontCharacter>,
    /// The character map's pairs, in the order they were set.
    pub remap: Vec<RemappedCharacter>,
    pub is_remapped: bool,
    pub kerning: i32,
    pub pages: Vec<FontPage>,
}

/// A page of a font: a texture, as `CreateTextureFromDC` makes it.
#[derive(Debug, Clone, PartialEq)]
pub struct FontPage {
    /// Its name, `<Font>_PageA` and on.
    pub name: String,
    pub image: Image,
    /// `bAlphaTexture` (anti-aliased), else `bMasked`.
    pub alpha: bool,
}

impl FontPage {
    /// The page as a texture `TEXTURE IMPORT` would save: one made with
    /// `new`, whose `MipZero` and `MaxColor` are the class's.
    pub fn editor_texture(&self) -> crate::EditorTexture {
        crate::EditorTexture {
            image: self.image.clone(),
            palette: Vec::new(),
            mip_zero: None,
            max_color: usagi_pkg::Color {
                r: 255,
                g: 255,
                b: 255,
                a: 255,
            },
            masked: !self.alpha,
            alpha: self.alpha,
        }
    }
}

/// The name of page `n` of font `font` (`CreateTextureFromDC`): a letter
/// for the first 26, then two.
pub fn page_name(font: &str, n: usize) -> String {
    let letter = |i: usize| char::from(b'A' + (i % 256) as u8);
    if n < 26 {
        format!("{font}_Page{}", letter(n))
    } else {
        format!("{font}_Page{}{}", letter(n / 26), letter(n % 26))
    }
}

/// An insertion-ordered `TMap<TCHAR,TCHAR>`: setting a key that's there
/// changes its value in place.
#[derive(Default)]
struct CharMap(Vec<(u16, u16)>);

impl CharMap {
    fn set(&mut self, key: u16, value: u16) {
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(pair) => pair.1 = value,
            None => self.0.push((key, value)),
        }
    }

    fn find(&self, key: u16) -> Option<u16> {
        self.0.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }
}

/// `FromHex`, and whether it's a digit at all.
fn hex(c: u16) -> Option<i32> {
    char::from_u32(u32::from(c))?.to_digit(16).map(|d| d as i32)
}

/// The characters from 256 that `UnicodeRange` asks for, as the factory
/// reads it: hexadecimal `From-To` ranges between commas, any other
/// character skipped (so a range with an en dash, `3000–303F`, is one
/// number with no end, and adds nothing).
fn unicode_range(range: &str) -> Vec<bool> {
    let mut chars = vec![false; 65536];
    let (mut from, mut to, mut dash) = (0i32, 0i32, false);
    let mut add = |from: i32, to: i32| {
        let mut i = from;
        while i <= to && (0..65536).contains(&i) {
            chars[i as usize] = true;
            i += 1;
        }
    };
    for c in range.encode_utf16() {
        if let Some(d) = hex(c) {
            if dash {
                to = to.wrapping_mul(16).wrapping_add(d);
            } else {
                from = from.wrapping_mul(16).wrapping_add(d);
            }
        } else if c == u16::from(b'-') {
            dash = true;
        } else if c == u16::from(b',') {
            add(from, to);
            (from, to, dash) = (0, 0, false);
        }
    }
    add(from, to);
    chars
}

/// A file's text as `appLoadFileToString` reads it (`Core/Src/UnMisc.cpp`):
/// UTF-16 after a byte-order mark (in either order) when the size is even,
/// otherwise each byte as a character.
pub fn load_file_to_string(bytes: &[u8]) -> Vec<u16> {
    let even = bytes.len() >= 2 && bytes.len().is_multiple_of(2);
    match bytes {
        [0xff, 0xfe, rest @ ..] if even => rest
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect(),
        [0xfe, 0xff, rest @ ..] if even => rest
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect(),
        _ => bytes.iter().map(|&b| u16::from(b)).collect(),
    }
}

fn is_alpha(c: u16) -> bool {
    (u16::from(b'a')..=u16::from(b'z')).contains(&c)
        || (u16::from(b'A')..=u16::from(b'Z')).contains(&c)
}

fn is_upper(c: u16) -> bool {
    (u16::from(b'A')..=u16::from(b'Z')).contains(&c)
}

/// The other case of an ASCII letter.
fn other_case(c: u16) -> u16 {
    if is_upper(c) { c + 32 } else { c - 32 }
}

/// A pen that collects zeno's path commands, in the page's pixels: the
/// glyph's origin at `x`, its baseline at `y`, leaning by `shear`.
struct Path2 {
    commands: Vec<zeno::Command>,
    x: f32,
    y: f32,
    shear: f32,
}

impl Path2 {
    fn point(&self, x: f32, y: f32) -> zeno::Point {
        zeno::Point::new(self.x + x + y * self.shear, self.y - y)
    }
}

impl OutlinePen for Path2 {
    fn move_to(&mut self, x: f32, y: f32) {
        self.commands.push(zeno::Command::MoveTo(self.point(x, y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.commands.push(zeno::Command::LineTo(self.point(x, y)));
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (c, p) = (self.point(cx0, cy0), self.point(x, y));
        self.commands.push(zeno::Command::QuadTo(c, p));
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (c0, c1, p) = (self.point(cx0, cy0), self.point(cx1, cy1), self.point(x, y));
        self.commands.push(zeno::Command::CurveTo(c0, c1, p));
    }
    fn close(&mut self) {
        self.commands.push(zeno::Command::Close);
    }
}

/// The page being drawn on: GDI's device context, the red of each pixel.
struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Canvas {
    /// `GetRValue( GetPixel( dc, x, y ) )`. Outside the bitmap `GetPixel`
    /// gives `CLR_INVALID`, whose red is `0xFF`: below it, as a page can be
    /// taller than it (a character taller than `VSize`), and right of it,
    /// where a negative `DropShadowX` reads a shadow's pixel. (`x` and `y`
    /// are never negative: the factory reads a shadow only from `i >= dx`
    /// and `j >= dy`.)
    fn get(&self, x: i64, y: i64) -> u8 {
        if y as usize >= self.height || x as usize >= self.width {
            return 0xFF;
        }
        self.pixels[y as usize * self.width + x as usize]
    }
}

/// The font, set up to draw at a size.
struct Drawer<'a> {
    font: FontRef<'a>,
    location: Location,
    hinting: HintingInstance,
    ascent: i32,
    height: i32,
    shear: f32,
    anti_alias: bool,
}

impl<'a> Drawer<'a> {
    fn glyph(&self, c: u16) -> GlyphId {
        self.font
            .charmap()
            .map(u32::from(c))
            .unwrap_or(GlyphId::NOTDEF)
    }

    /// The glyph's outline at `(x, y)` (the top of its cell), and its
    /// advance in whole pixels. A control character (C0, `DEL` or C1) has
    /// its glyph's advance but no outline: GDI draws nothing for one, where
    /// a font's `.notdef` would be a box.
    fn outline(&self, c: u16, x: f32, y: f32) -> (Vec<zeno::Command>, i32) {
        let glyph = self.glyph(c);
        let mut pen = Path2 {
            commands: Vec::new(),
            x,
            y: y + self.ascent as f32,
            shear: self.shear,
        };
        let outlines = self.font.outline_glyphs();
        let advance = outlines
            .get(glyph)
            .and_then(|outline| {
                outline
                    .draw(DrawSettings::hinted(&self.hinting, false), &mut pen)
                    .ok()
            })
            .and_then(|metrics| metrics.advance_width)
            .unwrap_or_else(|| {
                let metrics = self.font.glyph_metrics(self.hinting.size(), &self.location);
                metrics.advance_width(glyph).unwrap_or(0.0)
            });
        if is_control(c) {
            pen.commands.clear();
        }
        (pen.commands, advance.round() as i32)
    }

    /// `GetTextExtentPoint32` of one character: its advance, and the
    /// font's height.
    fn extent(&self, c: u16) -> (i32, i32) {
        (self.outline(c, 0.0, 0.0).1, self.height)
    }

    /// `TextOut`: white on the canvas, its cell's top left at `(x, y)`.
    /// The factory leaves the DC's background mode `OPAQUE`, so GDI first
    /// fills the cell (the character's advance by the font's height) with
    /// the black background, wiping out what earlier characters drew over
    /// it: one taller than the font (`〲`) reaches into the row below.
    ///
    /// Unlike GDI, nothing is drawn above `top`, the top of the
    /// character's box: ink there (an accent past the font's ascent, as
    /// `Ǻ`'s, or a glyph rounded a pixel above it) can't be seen in the
    /// character's box, and would be in the bottom of the boxes above it,
    /// or next to them, where filtering reads it.
    fn draw(&self, canvas: &mut Canvas, c: u16, x: i32, y: i32, top: i32) {
        let (commands, advance) = self.outline(c, x as f32, y as f32);
        let columns =
            x.clamp(0, canvas.width as i32)..(x + advance.max(0)).clamp(0, canvas.width as i32);
        for row in
            y.clamp(0, canvas.height as i32)..(y + self.height).clamp(0, canvas.height as i32)
        {
            let start = row as usize * canvas.width;
            canvas.pixels[start + columns.start as usize..start + columns.end as usize].fill(0);
        }
        if commands.is_empty() {
            return;
        }
        let (mask, place) = zeno::Mask::new(&commands[..]).render();
        for row in 0..place.height as i64 {
            for column in 0..place.width as i64 {
                let (px, py) = (i64::from(place.left) + column, i64::from(place.top) + row);
                if px < 0
                    || py < i64::from(top)
                    || px >= canvas.width as i64
                    || py >= canvas.height as i64
                {
                    continue;
                }
                let coverage = mask[(row * i64::from(place.width) + column) as usize];
                let pixel = &mut canvas.pixels[py as usize * canvas.width + px as usize];
                if self.anti_alias {
                    let over = u32::from(*pixel);
                    *pixel = (over + (255 - over) * u32::from(coverage) / 255) as u8;
                } else if coverage >= 128 {
                    *pixel = 255;
                }
            }
        }
    }
}

/// A control character: C0 (below space), `DEL`, or C1 (`0x80` to
/// `0x9F`).
fn is_control(c: u16) -> bool {
    c < 0x20 || (0x7F..=0x9F).contains(&c)
}

/// `appCeilLogTwo`.
fn ceil_log_two(n: u32) -> u32 {
    n.max(1).next_power_of_two().trailing_zeros()
}

/// Makes the font `options` asks for from `found`, as the factory makes
/// it (`UTrueTypeFontFactory::FactoryCreateNew`).
///
/// # Errors
///
/// [`Unusable::Unsupported`] for `Underline`, a page size that isn't a power of two (which
/// UnrealEd asserts on), and a font skrifa can't read or hint.
pub fn true_type_font(
    name: &str,
    found: &FoundFont,
    options: &TrueTypeOptions,
) -> Result<TrueTypeFont, Unusable> {
    let unsupported = |m: &str| Err(Unusable::Unsupported(m.to_string()));
    if options.underline {
        return unsupported("Underline isn't supported yet");
    }
    let (u_size, v_size) = (options.u_size, options.v_size);
    let power = |n: i32| n > 0 && (n & (n - 1)) == 0;
    if !power(u_size) || !power(v_size) {
        return Err(Unusable::Unsupported(format!(
            "a page of {u_size}×{v_size}: the sizes have to be powers of two"
        )));
    }
    let font = FontRef::from_index(&found.bytes, found.index)
        .map_err(|e| Unusable::Unsupported(format!("{}: {e}", found.path.display())))?;
    let location = match found.instance.and_then(|i| font.named_instances().get(i)) {
        Some(instance) => instance.location(),
        None => Location::default(),
    };

    // The characters: 256, and with `UnicodeRange` or files (`Path` and
    // `Wildcard`), those they ask for after them, remapped to follow on.
    let mut remap = CharMap::default();
    let mut inverse = CharMap::default();
    let use_files = !options.wildcard.is_empty() && !options.path.is_empty();
    let use_range = !options.unicode_range.is_empty();
    let mut is_remapped = false;
    let count = if use_files || use_range {
        is_remapped = true;
        for c in 0..256u16 {
            remap.set(c, c);
            inverse.set(c, c);
        }
        let mut wanted = if use_range {
            unicode_range(&options.unicode_range)
        } else {
            vec![false; 65536]
        };
        if use_files {
            for &c in &options.file_text {
                wanted[usize::from(c)] = true;
            }
        }
        let mut j = 256u16;
        for (i, _) in wanted.iter().enumerate().skip(256).filter(|(_, w)| **w) {
            remap.set(i as u16, j);
            inverse.set(j, i as u16);
            j = j.wrapping_add(1);
        }
        usize::from(j)
    } else {
        256
    };
    let chars: Vec<u16> = options.chars.encode_utf16().collect();
    if !is_remapped {
        // Letters with no other case among `Chars` are drawn for it.
        let needs = chars
            .iter()
            .any(|&c| is_alpha(c) && !chars.contains(&other_case(c)));
        if needs {
            is_remapped = true;
            for &c in &chars {
                remap.set(c, c);
                inverse.set(c, c);
                if is_alpha(c) && !chars.contains(&other_case(c)) {
                    remap.set(other_case(c), c);
                }
            }
        }
    }

    // `CreateFont( -appRound(Height * LOGPIXELSY / 72), ... )`: a negative
    // height is the em's, in pixels.
    let ppem = (options.height * PIXELS_PER_INCH / 72.0 + 0.5)
        .floor()
        .max(1.0);
    let target = if options.anti_alias {
        Target::default()
    } else {
        Target::Mono
    };
    let outlines = font.outline_glyphs();
    let hinting = HintingInstance::new(
        &outlines,
        Size::new(ppem),
        &location,
        HintingOptions {
            engine: skrifa::outline::Engine::Interpreter,
            target,
        },
    )
    .map_err(|e| Unusable::Unsupported(format!("{}: {e}", found.path.display())))?;
    // GDI's ascent and descent are the OS/2 table's Windows ones.
    let upem = font
        .head()
        .map(|h| f32::from(h.units_per_em()))
        .unwrap_or(1000.0);
    let scale = ppem / upem;
    let (win_ascent, win_descent) = match font.os2() {
        Ok(os2) => (
            f32::from(os2.us_win_ascent()),
            f32::from(os2.us_win_descent()),
        ),
        Err(_) => {
            let metrics = font.metrics(Size::unscaled(), &location);
            (metrics.ascent, -metrics.descent)
        }
    };
    let ascent = (win_ascent * scale).round() as i32;
    let descent = (win_descent * scale).round() as i32;
    let drawer = Drawer {
        font: font.clone(),
        location: location.clone(),
        hinting,
        ascent,
        height: ascent + descent,
        shear: if found.synthetic_italic { OBLIQUE } else { 0.0 },
        anti_alias: options.anti_alias,
    };

    let new_canvas = || Canvas {
        width: u_size as usize,
        height: v_size as usize,
        pixels: vec![0; (u_size * v_size) as usize],
    };
    let mut canvas = new_canvas();
    let mut characters = vec![FontCharacter::default(); count];
    // The canvases of the pages, and how many of their rows each takes:
    // made into textures once they're all drawn, at once.
    let mut pages: Vec<(Canvas, i32)> = Vec::new();
    let (mut x, mut y, mut row_height) = (0i32, 0i32, 0i32);
    for (ch, character) in characters.iter_mut().enumerate() {
        // An ASCII character `Chars` doesn't have is skipped.
        if ch < 256 && !chars.is_empty() && (ch == 0 || !chars.contains(&(ch as u16))) {
            continue;
        }
        let c = if is_remapped {
            inverse.find(ch as u16).unwrap_or(32)
        } else {
            ch as u16
        };
        let (mut cx, mut cy) = drawer.extent(c);
        cx += options.drop_shadow_x;
        cy += options.drop_shadow_y;
        if cx + x + 2 > u_size {
            x = 0;
            y += row_height + options.y_pad;
            row_height = 0;
        }
        let old_row_height = row_height;
        row_height = row_height.max(cy);
        if y + row_height > v_size {
            pages.push((
                std::mem::replace(&mut canvas, new_canvas()),
                y + old_row_height,
            ));
            (x, y, row_height) = (0, 0, 0);
        }
        let current = pages.len();
        character.start_u = (x - options.extend_box_left).clamp(0, u_size - 1);
        character.start_v = (y + 1 - options.extend_box_top).clamp(0, v_size - 1);
        character.u_size = (cx + options.extend_box_left + options.extend_box_right)
            .clamp(0, u_size - character.start_u);
        character.v_size = (cy + options.extend_box_top + options.extend_box_bottom)
            .clamp(0, v_size - character.start_v);
        character.texture_index = current as u8;
        drawer.draw(&mut canvas, c, x, y, character.start_v);
        x += cx + options.x_pad;
    }
    pages.push((canvas, y + row_height));
    let pages = {
        use rayon::prelude::*;
        pages
            .par_iter()
            .enumerate()
            .map(|(n, (canvas, height))| page(name, n, canvas, *height, options))
            .collect()
    };
    Ok(TrueTypeFont {
        characters,
        remap: remap
            .0
            .into_iter()
            .map(|(character, glyph)| RemappedCharacter { character, glyph })
            .collect(),
        is_remapped,
        kerning: options.kerning,
        pages,
    })
}

/// `CreateTextureFromDC`: the canvas's first rows as a page, `USize` wide
/// and the power of two at least `height` tall.
fn page(font: &str, n: usize, canvas: &Canvas, height: i32, options: &TrueTypeOptions) -> FontPage {
    let width = canvas.width;
    let rows = 1usize << ceil_log_two(height.max(0) as u32);
    let (dx, dy) = (
        i64::from(options.drop_shadow_x),
        i64::from(options.drop_shadow_y),
    );
    let shadowed = dx > 0 || dy > 0;
    let mut data = vec![0u8; width * rows * 4];
    for j in 0..rows as i64 {
        for i in 0..width as i64 {
            let char_alpha = canvas.get(i, j);
            let at = (j as usize * width + i as usize) * 4;
            if options.anti_alias {
                let shadow = if i >= dx && j >= dy && shadowed {
                    canvas.get(i - dx, j - dy)
                } else {
                    0
                };
                let f = f32::from(char_alpha) / 255.0;
                let alpha = (f32::from(char_alpha) + (1.0 - f) * f32::from(shadow)) as u8;
                data[at..at + 4].copy_from_slice(&[char_alpha, char_alpha, char_alpha, alpha]);
            } else {
                let shadow = if i >= dx && j >= dy {
                    canvas.get(i - dx, j - dy)
                } else {
                    0
                };
                let pixel = if char_alpha != 0 {
                    [255; 4]
                } else if shadow != 0 && shadowed {
                    [255, 255, 255, 0x7F]
                } else {
                    [0; 4]
                };
                data[at..at + 4].copy_from_slice(&pixel);
            }
        }
    }
    let mut image = Image {
        format: TextureFormat::Rgba8,
        levels: vec![Level {
            width,
            height: rows,
            data,
        }],
        palette: Vec::new(),
    };
    // `Compress` makes only DXT, with mipmaps (its default) unless
    // `Mipmaps` is off.
    let format = u8::try_from(options.compression)
        .map(TextureFormat::from_byte)
        .ok()
        .filter(|f| {
            matches!(
                f,
                TextureFormat::Dxt1 | TextureFormat::Dxt3 | TextureFormat::Dxt5
            )
        });
    if let Some(format) = format {
        image = image
            .compress(format, options.mipmaps)
            .expect("an RGBA8 image is compressed to DXT");
    }
    FontPage {
        name: page_name(font, n),
        image,
        alpha: options.anti_alias,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TrueType outlines are lines and quadratic curves; cubic ones come
    /// from CFF fonts.
    #[test]
    fn the_pen_takes_every_kind_of_segment() {
        let mut pen = Path2 {
            commands: Vec::new(),
            x: 10.0,
            y: 20.0,
            shear: 0.5,
        };
        pen.move_to(0.0, 0.0);
        pen.quad_to(1.0, 2.0, 3.0, 4.0);
        pen.curve_to(1.0, 2.0, 3.0, 4.0, 5.0, 6.0);
        pen.close();
        use zeno::{Command, Point};
        assert_eq!(
            pen.commands,
            [
                Command::MoveTo(Point::new(10.0, 20.0)),
                Command::QuadTo(Point::new(12.0, 18.0), Point::new(15.0, 16.0)),
                Command::CurveTo(
                    Point::new(12.0, 18.0),
                    Point::new(15.0, 16.0),
                    Point::new(18.0, 14.0)
                ),
                Command::Close,
            ]
        );
    }
}
