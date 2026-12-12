//! What UnrealEd's `TEXTURE IMPORT` (`Editor/Src/UnEdSrv.cpp:532`) does
//! with an image its texture factory has read (see
//! [`texture_factory`](crate::texture_factory)): the mipmaps
//! `UTexture::CreateMips` makes, the colours `CreateColorRange` sets, the
//! compression `UTexture::Compress` does, and the properties it saves the
//! texture with (`Engine/Src/UnTex.cpp`).

use usagi_pkg::{Color, ObjectRef, Property, PropertyType, Reading, TextureFormat};
use usagi_runtime::{CompiledClasses, Defaults, Value, changed_tags};

use crate::texture::{TEXTURE_CLASS, color_value, enumerated, texture_parts, to_byte};
use crate::{Image, ImportError, Level, NewTexture, Unusable};

/// What `TEXTURE IMPORT`'s options ask of the image.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditorOptions {
    /// `MIPS=`: whether it has mipmaps (on unless it says off).
    pub mips: bool,
    /// `MASKED=`.
    pub masked: bool,
    /// `ALPHA=` or `ALPHATEXTURE=`.
    pub alpha: bool,
    /// `MODULATED=`: mipmaps with a grey border, which a P8 image can't have.
    pub modulated: bool,
    /// `ADDITIVE=`: mipmaps with a black border.
    pub additive: bool,
    /// `DXT=`: compressed to `DXT1`, `DXT3` or `DXT5`.
    pub dxt: Option<TextureFormat>,
}

/// A texture as `TEXTURE IMPORT` makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorTexture {
    /// Its mipmaps, in the format it's saved in.
    pub image: Image,
    /// The palette of a `P8` image, which the texture refers to even when
    /// it's compressed (`Compress` leaves `Palette` as it is); empty for
    /// other images.
    pub palette: Vec<Color>,
    /// `MipZero`, if `CreateMips` sets it (not for `G16`).
    pub mip_zero: Option<Color>,
    /// `MaxColor`.
    pub max_color: Color,
    /// `bMasked`: only a `P8` texture keeps it.
    pub masked: bool,
    /// `bAlphaTexture`.
    pub alpha: bool,
}

const fn color(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color { r, g, b, a }
}

/// What `TEXTURE IMPORT` makes of `image`, with `options`:
///
/// - `CreateMips`: `MipZero`, the average colour (for `RGBA8`, a quarter of
///   it, as [`Image::mip_zero`] says; for a modulated or additive texture,
///   the border colour); then, with mipmaps, each one from the one before,
///   each pixel the average of 2×2 (see [`Image::with_mipmaps`]). A `P8`
///   image's mipmaps are averaged in true colour and then matched to the
///   palette (`UPalette::BestMatch`); a masked one's average only the
///   pixels that aren't colour 0, and a pixel with fewer than 2 of those is
///   colour 0. A modulated or additive texture always has mipmaps, and
///   each mipmap's edge pixels are the border colour, grey
///   (`128,128,128,0`) or black (`0,0,0,0`). Only `P8` keeps `bMasked`.
///   `G16` is left as it is.
/// - `CreateColorRange`: for `P8`, `MaxColor` is the largest of each
///   channel of the colours the mipmaps use; otherwise white.
/// - `Compress`, if `DXT=` asks: from the largest mipmap (a masked `P8`
///   one's colour 0 as transparent black, as the engine draws it), with
///   mipmaps if `MIPS=` or `MODULATED=` ask for them (see
///   [`Image::compress`]). `G16` isn't compressed, as the engine doesn't.
///
/// # Errors
///
/// [`Unusable::Malformed`] for a size that isn't a power of two on each
/// side, which `TEXTURE IMPORT` refuses; [`Unusable::Unsupported`] for a
/// modulated or additive `P8` image (the engine asserts), a modulated or
/// additive one compressed (nvDXT's border and fade aren't done), and an
/// image of any format but `P8`, `RGBA8` and `G16`.
pub fn editor_texture(image: Image, options: &EditorOptions) -> Result<EditorTexture, Unusable> {
    let (width, height) = (image.levels[0].width, image.levels[0].height);
    if !width.is_power_of_two() || !height.is_power_of_two() {
        return Err(Unusable::Malformed(format!(
            "it can't be imported because its dimensions are not powers of two ({}×{})",
            width, height
        )));
    }
    let special = options.modulated || options.additive;
    let border = if options.modulated {
        color(128, 128, 128, 0)
    } else {
        color(0, 0, 0, 0)
    };
    let full = options.mips || special;
    let first = Image {
        format: image.format,
        levels: vec![image.levels[0].clone()],
        palette: image.palette.clone(),
    };
    let mut masked = options.masked;
    let (made, mip_zero) = match image.format {
        TextureFormat::P8 if special => {
            return Err(Unusable::Unsupported(
                "MODULATED and ADDITIVE need a true colour image, not P8".to_string(),
            ));
        }
        TextureFormat::P8 => {
            let colors: Vec<Color> = first.levels[0]
                .data
                .iter()
                .map(|&i| image.palette[usize::from(i)])
                .collect();
            let mip_zero = mean(&colors, 1.0 / colors.len() as f32);
            let made = if full {
                p8_mipmaps(&first, masked)
            } else {
                first
            };
            (made, Some(mip_zero))
        }
        TextureFormat::Rgba8 => {
            masked = false;
            let mip_zero = if special {
                border
            } else {
                first.mip_zero().expect("RGBA8 has a MipZero")
            };
            let made = match (full, special) {
                (false, _) => first,
                (true, false) => first.with_mipmaps().expect("a power of two in RGBA8"),
                (true, true) => {
                    let levels =
                        cascade(&bgra_colors(&first.levels[0]), width, height, Some(border))
                            .into_iter()
                            .map(|(width, height, colors)| Level {
                                width,
                                height,
                                data: colors.iter().flat_map(|c| [c.b, c.g, c.r, c.a]).collect(),
                            })
                            .collect();
                    Image {
                        format: TextureFormat::Rgba8,
                        levels,
                        palette: Vec::new(),
                    }
                }
            };
            (made, Some(mip_zero))
        }
        TextureFormat::G16 => (first, None),
        other => {
            return Err(Unusable::Unsupported(format!(
                "a texture isn't imported from {}",
                other.name()
            )));
        }
    };
    let max_color = if made.format == TextureFormat::P8 {
        let mut max = color(0, 0, 0, 0);
        for level in &made.levels {
            for &i in &level.data {
                let c = made.palette[usize::from(i)];
                max = color(
                    max.r.max(c.r),
                    max.g.max(c.g),
                    max.b.max(c.b),
                    max.a.max(c.a),
                );
            }
        }
        max
    } else {
        color(255, 255, 255, 255)
    };
    let palette = made.palette.clone();
    let image = match options.dxt {
        Some(format) if made.format != TextureFormat::G16 => {
            if special {
                return Err(Unusable::Unsupported(
                    "DXT with MODULATED or ADDITIVE isn't supported (nvDXT's border and fade)"
                        .to_string(),
                ));
            }
            let mut source = Image {
                format: made.format,
                levels: vec![made.levels[0].clone()],
                palette: made.palette.clone(),
            };
            if source.format == TextureFormat::P8 && masked {
                source.palette[0] = color(0, 0, 0, 0);
            }
            // The engine asks for mipmaps if `MODULATED` too, refused above.
            source.compress(format, options.mips)?
        }
        _ => made,
    };
    Ok(EditorTexture {
        palette,
        image,
        mip_zero,
        max_color,
        masked,
        alpha: options.alpha,
    })
}

/// An `RGBA8` level's pixels as colours (it's stored blue first).
fn bgra_colors(level: &Level) -> Vec<Color> {
    level
        .data
        .chunks_exact(4)
        .map(|p| color(p[2], p[1], p[0], p[3]))
        .collect()
}

/// `FColor(C * Scale)` of the sum `C` of colours' `FColor::Plane`s, as the
/// engine's compiled code works it out: each channel `c / 255.f`, which
/// the compiler makes `c` times the `FLOAT` reciprocal of 255, added up in
/// `FLOAT`s. That gives every mipmap byte of Darkest Hour's `RGBA8`
/// textures and of Killing Floor's `P8` `Engine.DefaultTexture`.
fn mean(colors: &[Color], scale: f32) -> Color {
    let channel = |get: fn(&Color) -> u8| {
        let sum: f32 = colors
            .iter()
            .map(|c| f32::from(get(c)) * (1.0 / 255.0f32))
            .sum();
        to_byte(sum * scale)
    };
    color(
        channel(|c| c.r),
        channel(|c| c.g),
        channel(|c| c.b),
        channel(|c| c.a),
    )
}

/// The mipmaps `CreateMips` makes from `first`, a `width`×`height` image's
/// colours, down to 1×1, the first included: each pixel the average of 2×2
/// of the one before (2×1 where a side is 1), and with `border`, each
/// mipmap's edge pixels that colour.
pub(crate) fn cascade(
    first: &[Color],
    width: usize,
    height: usize,
    border: Option<Color>,
) -> Vec<(usize, usize, Vec<Color>)> {
    let count = width.max(height).ilog2() as usize + 1;
    let mut levels = vec![(width, height, first.to_vec())];
    while levels.len() < count {
        let (source_width, source_height, source) = levels.last().expect("there's a first");
        let (w, h) = ((source_width / 2).max(1), (source_height / 2).max(1));
        let across = usize::from(*source_width > 1);
        let down = usize::from(*source_height > 1) * source_width;
        let mut colors = Vec::with_capacity(w * h);
        for v in 0..h {
            for u in 0..w {
                if let Some(border) = border
                    && (u == 0 || v == 0 || u == w - 1 || v == h - 1)
                {
                    colors.push(border);
                    continue;
                }
                let at = u * 2 + v * 2 * source_width;
                let four = [at, at + across, at + down, at + across + down].map(|i| source[i]);
                colors.push(mean(&four, 0.25));
            }
        }
        levels.push((w, h, colors));
    }
    levels
}

/// A `P8` image with a whole chain of mipmaps, as `CreateMips` makes
/// them (see [`editor_texture`]).
fn p8_mipmaps(first: &Image, masked: bool) -> Image {
    let palette = &first.palette;
    let level = &first.levels[0];
    let (width, height) = (level.width, level.height);
    let true_colors: Vec<Color> = level
        .data
        .iter()
        .map(|&i| palette[usize::from(i)])
        .collect();
    let mut levels = vec![level.clone()];
    if !masked {
        for (w, h, colors) in cascade(&true_colors, width, height, None)
            .into_iter()
            .skip(1)
        {
            levels.push(Level {
                width: w,
                height: h,
                data: colors.iter().map(|&c| best_match(palette, c, 0)).collect(),
            });
        }
    } else {
        let count = width.max(height).ilog2() as usize + 1;
        let mut source_colors = true_colors;
        while levels.len() < count {
            let source = levels.last().expect("there's a first");
            let (sw, sh) = (source.width, source.height);
            let (w, h) = ((sw / 2).max(1), (sh / 2).max(1));
            let (across, down) = (usize::from(sw > 1), usize::from(sh > 1));
            let mut indices = Vec::with_capacity(w * h);
            let mut colors = Vec::with_capacity(w * h);
            for v in 0..h {
                for u in 0..w {
                    let at = v * 2 * sw + u * 2;
                    let used: Vec<Color> = [0, 1]
                        .iter()
                        .flat_map(|&i| [0, 1].map(|j| at + (i & across) + (j & down) * sw))
                        .filter(|&p| source.data[p] != 0)
                        .map(|p| source_colors[p])
                        .collect();
                    if used.len() >= 2 {
                        let c = mean(&used, 1.0 / used.len() as f32);
                        indices.push(best_match(palette, c, 1));
                        colors.push(c);
                    } else {
                        indices.push(0);
                        colors.push(color(0, 0, 0, 255));
                    }
                }
            }
            levels.push(Level {
                width: w,
                height: h,
                data: indices,
            });
            source_colors = colors;
        }
    }
    Image {
        format: TextureFormat::P8,
        levels,
        palette: palette.clone(),
    }
}

/// `UPalette::BestMatch`: the colour of `palette`, from `first` on, nearest
/// `c`, green weighed 8, red 4 and blue 1; the first of those as near.
pub(crate) fn best_match(palette: &[Color], c: Color, first: usize) -> u8 {
    let (mut best_delta, mut best_unscaled, mut best) = (i32::MAX, i32::MAX, first);
    let square = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
    for (i, candidate) in palette.iter().enumerate().skip(first) {
        let green = square(candidate.g, c.g);
        if green < best_unscaled {
            let delta = 8 * green + 4 * square(candidate.r, c.r) + square(candidate.b, c.b);
            if delta < best_delta {
                best = i;
                best_delta = delta;
                best_unscaled = (delta + 7) >> 3;
            }
        }
    }
    best as u8
}

/// The properties `TEXTURE IMPORT` sets that don't come from the image.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditorProperties {
    /// `LODSET=`, as a number.
    pub lod_set: Option<u8>,
    /// `NORMALLOD=`: 0 unless it says.
    pub normal_lod: i32,
    /// `UCLAMPMODE=` and `VCLAMPMODE=`: `Some(true)` for `CLAMP`,
    /// `Some(false)` for `WRAP`.
    pub u_clamp: Option<bool>,
    pub v_clamp: Option<bool>,
}

/// The texture's mipmaps, and the properties that describe them: as
/// [`texture_from_image`](crate::texture_from_image) gives them, for
/// any format `TEXTURE IMPORT` makes.
pub fn editor_texture_data(texture: &EditorTexture) -> NewTexture {
    texture_parts(&texture.image)
}

/// The tagged properties of a texture `TEXTURE IMPORT` makes, as it saves
/// them: those whose values differ from `Engine.Texture`'s defaults (read
/// from `classes`), in its properties' order. They're `Format`, the sizes,
/// `MipZero` and `MaxColor`, `bMasked`, `bAlphaTexture`, `NormalLOD`,
/// `LODSet` and the clamp modes if given, and `Palette`, `palette` if it
/// isn't [`ObjectRef::Null`]. Enums' values are the game's by their names
/// (`TEXF_P8`, `TC_Clamp`).
///
/// # Errors
///
/// [`ImportError::Game`] if `classes` has no `Engine.Texture` or it lacks
/// one of those properties.
pub fn editor_texture_tags(
    classes: &CompiledClasses,
    texture: &EditorTexture,
    properties: &EditorProperties,
    palette: ObjectRef,
) -> Result<Vec<Property>, ImportError> {
    let game = |message: String| ImportError::Game(message);
    let defaults = texture_defaults(classes)?;
    let layout = defaults.layout().clone();
    let NewTexture { spec, .. } = editor_texture_data(texture);
    let format = enumerated(&layout, "Format", &spec.format.name())?;
    let mut wanted = vec![
        ("Format", Value::Byte(format)),
        ("USize", Value::Int(spec.u_size)),
        ("VSize", Value::Int(spec.v_size)),
        ("UBits", Value::Byte(spec.u_bits)),
        ("VBits", Value::Byte(spec.v_bits)),
        ("UClamp", Value::Int(spec.u_clamp)),
        ("VClamp", Value::Int(spec.v_clamp)),
        (
            "MaxColor",
            color_value(&layout, "MaxColor", texture.max_color),
        ),
        ("bMasked", Value::Bool(texture.masked)),
        ("bAlphaTexture", Value::Bool(texture.alpha)),
        ("NormalLOD", Value::Int(properties.normal_lod)),
    ];
    if let Some(mip_zero) = texture.mip_zero {
        wanted.push(("MipZero", color_value(&layout, "MipZero", mip_zero)));
    }
    if let Some(lod_set) = properties.lod_set {
        wanted.push(("LODSet", Value::Byte(lod_set)));
    }
    for (property, clamp) in [
        ("UClampMode", properties.u_clamp),
        ("VClampMode", properties.v_clamp),
    ] {
        if let Some(clamp) = clamp {
            let mode = if clamp { "TC_Clamp" } else { "TC_Wrap" };
            wanted.push((property, Value::Byte(enumerated(&layout, property, mode)?)));
        }
    }
    let mut values = (*defaults).clone();
    for (name, value) in wanted {
        if value == Value::Unknown {
            return Err(game(format!("{}'s {} isn't a Color", TEXTURE_CLASS, name)));
        }
        let property = layout
            .find(name)
            .ok_or_else(|| game(format!("{} has no property {}", TEXTURE_CLASS, name)))?;
        values.set(property, 0, value);
    }
    let mut tags = changed_tags(&values, &defaults).map_err(|e| game(e.to_string()))?;
    if palette != ObjectRef::Null {
        let index = |name: &str| layout.find(name);
        let at = index("Palette")
            .ok_or_else(|| game(format!("{} has no property Palette", TEXTURE_CLASS)))?;
        let position = tags
            .iter()
            .position(|tag| index(&tag.name).is_some_and(|i| i > at))
            .unwrap_or(tags.len());
        tags.insert(
            position,
            Property {
                name: "Palette".to_string(),
                kind: PropertyType::Object,
                struct_name: None,
                array_index: 0,
                offset: 0,
                value_offset: 0,
                size: 0,
                tag_size: 0,
                value: usagi_pkg::Value::Object(palette),
                reading: Reading::Declared,
            },
        );
    }
    Ok(tags)
}

/// `Engine.Texture`'s defaults.
fn texture_defaults(
    classes: &CompiledClasses,
) -> Result<std::sync::Arc<usagi_runtime::Values>, ImportError> {
    let game = |message: String| ImportError::Game(message);
    let scope = classes
        .find_class(TEXTURE_CLASS)
        .ok_or_else(|| game(format!("{} isn't in the game's packages", TEXTURE_CLASS)))?;
    Defaults::new(classes)
        .of(&scope)
        .ok_or_else(|| game(format!("{}'s defaults can't be worked out", TEXTURE_CLASS)))
}

/// The tags of a page of a TrueType font (`CreateTextureFromDC`): what
/// [`editor_texture_tags`] gives for it, with `LODSet` `LODSET_None` (by
/// its name in the game's `ELODSet`), no palette and no `MipZero`.
///
/// # Errors
///
/// As [`editor_texture_tags`], and when `ELODSet` has no `LODSET_None`.
pub fn font_page_tags(
    classes: &CompiledClasses,
    page: &crate::FontPage,
) -> Result<Vec<Property>, ImportError> {
    let defaults = texture_defaults(classes)?;
    let lod_set = enumerated(defaults.layout(), "LODSet", "LODSET_None")?;
    let properties = EditorProperties {
        lod_set: Some(lod_set),
        ..EditorProperties::default()
    };
    editor_texture_tags(
        classes,
        &page.editor_texture(),
        &properties,
        ObjectRef::Null,
    )
}
