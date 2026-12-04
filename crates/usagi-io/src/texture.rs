//! Making a texture from an [`Image`] and adding it to a package.
//!
//! What the engine's own editor does (`UTextureFactory`, then `TEXTURE
//! IMPORT` in `Editor/Src/UnEdSrv.cpp`): the image's pixels become the
//! texture's mipmaps, with a chain made by `UTexture::CreateMips` for an
//! uncompressed image and as they are for a compressed one, and the
//! tagged properties are what differs from `Engine.Texture`'s defaults.
//! What the engine needs of the result is checked
//! ([`usagi_pkg::Texture::problems`]) before anything is added.

use std::fmt;
use std::sync::Arc;

use usagi_pkg::archive::{LazyArray, Saver, Serialize};
use usagi_pkg::{
    Color, Error, Mipmap, ObjectFlags, ObjectRef, PackageEditor, Texture, TextureFormat,
    TextureSpec, write_properties,
};
use usagi_runtime::{CompiledClasses, Defaults, Type, Value, changed_tags};

use crate::{Image, Level, Unusable};

/// The flags of a texture other packages can use: `RF_Public`,
/// `RF_Standalone` and the three `RF_LoadFor*`, as UnrealEd saves an
/// imported one (values from `Core/Inc/UnObjBas.h`; the packages don't say
/// which flags an importer gives).
pub const TEXTURE_FLAGS: ObjectFlags = ObjectFlags(0x000F_0004);

/// The class that textures are of.
const TEXTURE_CLASS: &str = "Engine.Texture";

impl Image {
    /// The image with a whole chain of mipmaps, as `UTexture::CreateMips`
    /// makes them for `TEXF_RGBA8`: each pixel of a mipmap is the average of
    /// 2×2 of the one before it, down to 1×1, worked out in
    /// floating point and truncated, as the engine does. It gives the engine's
    /// bytes, but for about 1 in 1,000, which are 1 more or less (the
    /// engine's floating point is the compiler's; see the code). An image with more than one mipmap has its smaller
    /// ones replaced.
    ///
    /// # Errors
    ///
    /// [`Unusable::Unsupported`] for an image that isn't `RGBA8` (the engine
    /// makes P8 mipmaps by matching its palette, which isn't done; compressed
    /// ones aren't made, since decoding them and compressing again would
    /// add to their artifacts), and for a size that isn't a power of two.
    pub fn with_mipmaps(&self) -> Result<Image, Unusable> {
        if self.format != TextureFormat::Rgba8 {
            return Err(Unusable::Unsupported(format!(
                "mipmaps are made only for RGBA8, not {}",
                self.format.name()
            )));
        }
        let first = &self.levels[0];
        if !first.width.is_power_of_two() || !first.height.is_power_of_two() {
            return Err(Unusable::Unsupported(format!(
                "{}×{} isn't a power of two on each side",
                first.width, first.height
            )));
        }
        let count = first.width.max(first.height).ilog2() as usize + 1;
        let mut levels = vec![first.clone()];
        while levels.len() < count {
            let source = levels.last().expect("there's a first");
            let (width, height) = ((source.width / 2).max(1), (source.height / 2).max(1));
            // Which of the 2×2 pixels are different pixels: where a side
            // is 1, the pixel is its own neighbour.
            let across = usize::from(source.width > 1);
            let down = usize::from(source.height > 1) * source.width;
            let mut data = Vec::with_capacity(width * height * 4);
            for v in 0..height {
                for u in 0..width {
                    let at = u * 2 + v * 2 * source.width;
                    let pixels = [at, at + across, at + down, at + across + down];
                    for channel in 0..4 {
                        // The sum of `FColor::Plane`s (a channel over 255 as a
                        // `FLOAT`), a quarter of it, and `FColor(FPlane)`.
                        // The sum is kept in more bits than a `FLOAT`
                        // has, as the engine's compiler keeps it in a
                        // register: of Darkest Hour's textures' mipmaps,
                        // that gives the bytes in all but about 1 in 1,000
                        // (off by one), and plain `f32`s all but 1 in 300.
                        let sum: f64 = pixels
                            .iter()
                            .map(|&pixel| {
                                f64::from(f32::from(source.data[pixel * 4 + channel]) / 255.0)
                            })
                            .sum();
                        data.push(to_byte((sum * 0.25) as f32));
                    }
                }
            }
            levels.push(Level {
                width,
                height,
                data,
            });
        }
        Ok(Image {
            format: self.format,
            levels,
            palette: Vec::new(),
        })
    }

    /// The colour `UTexture::CreateMips` stores as `MipZero`, "the overall
    /// average colour of the texture", from its largest mipmap: the sum of
    /// its pixels' channels as fractions, times the reciprocal of its number
    /// of *bytes*, not pixels, so it's a quarter of the average, as the
    /// engine's is (`FColor(C/Mips(0).DataArray.Num())`). A compressed image
    /// is decoded for it, which is only for this colour.
    ///
    /// # Errors
    ///
    /// [`Unusable::Unsupported`] for an image of a format other than `RGBA8`
    /// and the compressed ones: the engine's other formats have no
    /// `MipZero` made here.
    pub fn mip_zero(&self) -> Result<Color, Unusable> {
        let (bgra, bytes): (Vec<u8>, usize) = match self.format {
            TextureFormat::Rgba8 => (self.levels[0].data.clone(), self.levels[0].data.len()),
            format if format.is_dxt() => {
                let Image { levels, .. } = self.level(0);
                let rgba =
                    crate::dxt::decode(format, levels[0].width, levels[0].height, &levels[0].data);
                let bgra: Vec<u8> = rgba
                    .chunks_exact(4)
                    .flat_map(|p| [p[2], p[1], p[0], p[3]])
                    .collect();
                let bytes = bgra.len();
                (bgra, bytes)
            }
            other => {
                return Err(Unusable::Unsupported(format!(
                    "no MipZero is made for {}",
                    other.name()
                )));
            }
        };
        let mut sum = [0.0f32; 4];
        for pixel in bgra.chunks_exact(4) {
            for (total, channel) in sum.iter_mut().zip([2, 1, 0, 3]) {
                *total += f32::from(pixel[channel]) / 255.0;
            }
        }
        let scale = 1.0 / bytes as f32;
        Ok(Color {
            r: to_byte(sum[0] * scale),
            g: to_byte(sum[1] * scale),
            b: to_byte(sum[2] * scale),
            a: to_byte(sum[3] * scale),
        })
    }
}

/// `MipZero`'s value: a `Color`'s members in the order the layout has them
/// (blue first), if that's what `MipZero` is.
fn color_value(layout: &usagi_runtime::Layout, color: Color) -> Option<Value> {
    let property = layout.find("MipZero")?;
    let usagi_runtime::Type::Struct(members) = &layout.properties()[property].ty else {
        return None;
    };
    let mut slots = vec![Value::Byte(0); members.slots()];
    for (name, byte) in [
        ("R", color.r),
        ("G", color.g),
        ("B", color.b),
        ("A", color.a),
    ] {
        let slot = members.find(name).and_then(|i| members.slot(i, 0))?;
        slots[slot] = Value::Byte(byte);
    }
    Some(Value::Struct(slots))
}

/// `FColor(FPlane)`'s conversion of a channel: `Clamp(appFloor(x*255), 0,
/// 255)`.
fn to_byte(fraction: f32) -> u8 {
    (f64::from(fraction) * 255.0).floor().clamp(0.0, 255.0) as u8
}

/// A texture made from an image: its mipmaps, and what its properties say
/// about them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTexture {
    pub spec: TextureSpec,
    pub texture: Texture,
}

/// The texture of an image, as its mipmaps with the properties (`Format`,
/// `USize`, ...) that describe them, checked against what the engine
/// requires of one ([`Texture::problems`]). Its pixels are used as they
/// are.
///
/// # Errors
///
/// [`Unusable::Unsupported`] for a format that isn't `RGBA8`, `DXT1`,
/// `DXT3` or `DXT5` (`L8` can't be drawn; no source makes `P8` with the
/// palette a texture needs, or `G16`), and [`Unusable::Malformed`] for what
/// the engine would fail on: a size that isn't a power of two, a mipmap
/// that isn't half the one before, or one with the wrong number of bytes.
pub fn texture_from_image(image: &Image) -> Result<NewTexture, Unusable> {
    if !matches!(
        image.format,
        TextureFormat::Rgba8 | TextureFormat::Dxt1 | TextureFormat::Dxt3 | TextureFormat::Dxt5
    ) {
        return Err(Unusable::Unsupported(format!(
            "a texture can be made of RGBA8, DXT1, DXT3 or DXT5, not {}",
            image.format.name()
        )));
    }
    let first = &image.levels[0];
    // A size that doesn't fit isn't a power of two that does, so it's one of
    // the problems below.
    let size = |value: usize| i32::try_from(value).unwrap_or(i32::MAX);
    let (u_size, v_size) = (size(first.width), size(first.height));
    let bits = |size: usize| size.max(1).ilog2() as u8;
    let mips = image
        .levels
        .iter()
        .map(|level| Mipmap {
            data: LazyArray {
                seek_pos: None,
                items: level.data.clone(),
            },
            u_size: level.width as i32,
            v_size: level.height as i32,
            u_bits: bits(level.width),
            v_bits: bits(level.height),
        })
        .collect();
    let spec = TextureSpec {
        format: image.format,
        u_size,
        v_size,
        u_bits: bits(first.width),
        v_bits: bits(first.height),
        u_clamp: u_size,
        v_clamp: v_size,
        has_palette: false,
    };
    let texture = Texture { mips };
    let problems = texture.problems(&spec);
    if problems.is_empty() {
        Ok(NewTexture { spec, texture })
    } else {
        Err(Unusable::Malformed(problems.join("; ")))
    }
}

/// How a texture's alpha is used, which is `bAlphaTexture` and `bMasked`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transparency {
    /// Opaque: neither property.
    None,
    /// Smooth transparency: `bAlphaTexture` (UnrealEd's `Alpha=`).
    Alpha,
    /// A cutout, where each pixel is there or isn't: `bMasked`.
    Masked,
}

impl Image {
    /// What the alpha of the image's first mipmap says: no pixel with less
    /// than full alpha is [`Transparency::None`], every pixel fully
    /// transparent or fully opaque is [`Transparency::Masked`], and anything
    /// in between is [`Transparency::Alpha`]. A compressed image is
    /// decoded for it. Formats with no alpha (`L8`, `G16`, `P8` without
    /// an alpha in its palette) are opaque.
    pub fn transparency(&self) -> Transparency {
        let level = &self.levels[0];
        let alphas: Vec<u8> = match self.format {
            TextureFormat::Rgba8 => level.data.chunks_exact(4).map(|p| p[3]).collect(),
            format if format.is_dxt() => {
                crate::dxt::decode(format, level.width, level.height, &level.data)
                    .chunks_exact(4)
                    .map(|p| p[3])
                    .collect()
            }
            _ => Vec::new(),
        };
        if alphas.iter().all(|&a| a == 255) {
            Transparency::None
        } else if alphas.iter().all(|&a| a == 0 || a == 255) {
            Transparency::Masked
        } else {
            Transparency::Alpha
        }
    }
}

/// What to make a texture with, besides its image.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextureOptions {
    /// How its alpha is used; detected from the image
    /// ([`Image::transparency`]) if `None`.
    pub transparency: Option<Transparency>,
    /// `LODSet`, if it isn't the class's default: a value of the game's
    /// `ELODSet` by name (`Interface` or `LODSET_Interface`) or number.
    pub lod_set: Option<String>,
}

/// Why a texture wasn't added to a package.
#[derive(Debug)]
pub enum ImportError {
    /// The image can't be a texture.
    Image(Unusable),
    /// The package can't be changed that way.
    Package(Error),
    /// Something it needs of the game isn't there: `Engine.Texture`, or one
    /// of its properties.
    Game(String),
    /// A value that isn't one the game's declaration allows.
    Invalid(String),
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImportError::Image(e) => write!(f, "can't make a texture of the image: {}", e),
            ImportError::Package(e) => write!(f, "{}", e),
            ImportError::Game(message) | ImportError::Invalid(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ImportError {}

impl From<Unusable> for ImportError {
    fn from(e: Unusable) -> ImportError {
        ImportError::Image(e)
    }
}

impl From<Error> for ImportError {
    fn from(e: Error) -> ImportError {
        ImportError::Package(e)
    }
}

/// Adds a texture to a package: an export `path` (`Walls.Brick`, a group
/// and a name: the groups are made if they aren't there) of class
/// `Engine.Texture`, with the flags of a texture others can use
/// ([`TEXTURE_FLAGS`]).
///
/// The image's pixels are used as they are, mipmaps and all: only
/// an uncompressed (`RGBA8`) image with a single mipmap is given a chain, if
/// `mipmaps` (see [`Image::with_mipmaps`]); a compressed image with a single
/// mipmap isn't given more, since that would decode it and compress it
/// again. The properties saved are those that differ from `Engine.Texture`'s
/// defaults, read from `classes`.
///
/// # Errors
///
/// [`ImportError::Image`] if the image can't be a texture (see
/// [`texture_from_image`]), or `mipmaps` is asked for and can't be done;
/// [`ImportError::Game`] if `classes` has no `Engine.Texture`, or it has no
/// property one of the texture's tags needs; [`ImportError::Package`] if
/// something is in the way (an export of that name, or a group that's
/// something else).
pub fn import_texture(
    editor: &mut PackageEditor,
    classes: &CompiledClasses,
    path: &str,
    image: Image,
    mipmaps: bool,
    options: TextureOptions,
) -> Result<ObjectRef, ImportError> {
    let (group, name) = path.rsplit_once('.').unwrap_or(("", path));
    if name.is_empty() {
        return Err(Error::Unwritable(format!("{:?} has no name", path)).into());
    }
    let image = if mipmaps && image.levels.len() == 1 {
        image.with_mipmaps()?
    } else {
        image
    };
    let NewTexture { spec, texture } = texture_from_image(&image)?;

    // The class's defaults, and the object's values: what it's saved
    // against, as the engine does.
    let game = |message: String| ImportError::Game(message);
    let scope = classes
        .find_class(TEXTURE_CLASS)
        .ok_or_else(|| game(format!("{} isn't in the game's packages", TEXTURE_CLASS)))?;
    let defaults = Defaults::new(classes)
        .of(&scope)
        .ok_or_else(|| game(format!("{}'s defaults can't be worked out", TEXTURE_CLASS)))?;
    let layout = Arc::clone(defaults.layout());
    let mip_zero = image
        .mip_zero()
        .expect("a texture is made of formats that have a MipZero");
    // The format's value is the game's `ETextureFormat`'s, by its name.
    let format = enumerated(&layout, "Format", &spec.format.name())?;
    let transparency = options.transparency.unwrap_or_else(|| image.transparency());
    let mut wanted = vec![
        ("Format", Value::Byte(format)),
        ("USize", Value::Int(spec.u_size)),
        ("VSize", Value::Int(spec.v_size)),
        ("UBits", Value::Byte(spec.u_bits)),
        ("VBits", Value::Byte(spec.v_bits)),
        ("UClamp", Value::Int(spec.u_clamp)),
        ("VClamp", Value::Int(spec.v_clamp)),
        (
            "MipZero",
            color_value(&layout, mip_zero).unwrap_or(Value::Unknown),
        ),
        (
            "bAlphaTexture",
            Value::Bool(transparency == Transparency::Alpha),
        ),
        ("bMasked", Value::Bool(transparency == Transparency::Masked)),
    ];
    if let Some(text) = &options.lod_set {
        let value = enumerated(&layout, "LODSet", text)?;
        wanted.push(("LODSet", Value::Byte(value)));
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
    let tags = changed_tags(&values, &defaults).map_err(|e| game(e.to_string()))?;

    // Everything in the package that the texture needs is added before
    // anything that's written, since adding a name moves the data.
    let outer = editor.group(group)?;
    if editor.find_export(outer, name).is_some() {
        return Err(Error::Unwritable(format!("{} is there already", path)).into());
    }
    let engine = editor
        .import("Core", "Package", ObjectRef::Null, "Engine")
        .expect("an import with no outer is always possible");
    let class = editor
        .import("Core", "Class", engine, "Texture")
        .expect("an import of an import is always possible");
    let tagged = write_properties(&tags, editor).expect("tags of these kinds can be written");
    let (version, licensee) = (editor.summary.version(), editor.summary.licensee_version());
    Ok(
        editor.add(class, outer, name, TEXTURE_FLAGS, move |offset| {
            // The mipmaps' absolute offsets are where they'll be: after the
            // tags, at the export's offset.
            let mut saver = Saver::new(version, licensee).at(offset + tagged.len());
            texture
                .clone()
                .serialize(&mut saver)
                .expect("a texture that has no problems can be saved");
            let mut data = tagged.clone();
            data.extend(saver.into_bytes());
            Ok(data)
        }),
    )
}

/// The value of the enum property `property` that `text` means (see
/// [`usagi_runtime::Enum::find`]), by the game's own declaration of it.
fn enumerated(
    layout: &usagi_runtime::Layout,
    property: &str,
    text: &str,
) -> Result<u8, ImportError> {
    let game = |message: String| ImportError::Game(message);
    let index = layout
        .find(property)
        .ok_or_else(|| game(format!("{} has no property {}", TEXTURE_CLASS, property)))?;
    let Type::Byte(Some(set)) = &layout.properties()[index].ty else {
        return Err(game(format!(
            "{}'s {} isn't an enum",
            TEXTURE_CLASS, property
        )));
    };
    set.find(text).ok_or_else(|| {
        ImportError::Invalid(format!(
            "{} isn't a {}: it's one of {}",
            text,
            set.name,
            set.values.join(", ")
        ))
    })
}
