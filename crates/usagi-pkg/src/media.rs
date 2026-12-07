//! Textures', palettes' and sounds' native data (`UTexture::Serialize` and
//! `UPalette::Serialize` in `Engine/Src/UnTex.cpp`, `USound::Serialize` in
//! `Engine/Src/UnAudio.cpp`).

use crate::archive::{Archive, FString, LazyArray, NameRef, Serialize};
use crate::{Error, ObjectRef, Package, Result};

/// The first version in which every texture has one array of mipmaps.
/// Before it, a texture with `bHasComp` has two (`OLDbHasComp`).
pub const TEXTURE_MIPS_VERSION: u16 = 84;

/// A mipmap (`FMipmap`, `Engine/Inc/UnTex.h`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mipmap {
    /// The pixels, in the texture's `Format`.
    pub data: LazyArray<u8>,
    pub u_size: i32,
    pub v_size: i32,
    /// The base-2 logarithm of `u_size`.
    pub u_bits: u8,
    /// The base-2 logarithm of `v_size`.
    pub v_bits: u8,
}

impl Serialize for Mipmap {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        self.data.serialize(ar)?;
        ar.i32(&mut self.u_size, "mipmap")?;
        ar.i32(&mut self.v_size, "mipmap")?;
        ar.u8(&mut self.u_bits, "mipmap")?;
        ar.u8(&mut self.v_bits, "mipmap")
    }
}

/// A texture's native data, after its tagged properties: its mipmaps,
/// largest first (`SerializeMips`). From version
/// [`TEXTURE_MIPS_VERSION`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Texture {
    pub mips: Vec<Mipmap>,
}

impl Serialize for Texture {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        ar.array_of(&mut self.mips, "texture's mipmaps")
    }
}

impl Package {
    /// Export `export`'s data from `offset` (where its tagged properties
    /// end) as a texture's. Returns it and where it ends: a subclass of
    /// `Texture` may have more after it.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidData`] if the package is older than
    /// [`TEXTURE_MIPS_VERSION`], or the data is malformed.
    ///
    /// # Panics
    ///
    /// If `export` is out of range.
    pub fn texture(&self, export: usize, offset: usize) -> Result<(Texture, usize)> {
        if self.summary.version() < TEXTURE_MIPS_VERSION {
            return Err(Error::InvalidData {
                offset,
                reason: format!(
                    "textures before version {} aren't read",
                    TEXTURE_MIPS_VERSION
                ),
            });
        }
        self.read_native(export, offset)
    }
}

/// A texture's pixel format (`ETextureFormat`,
/// `Engine/Inc/UnRenderResource.h`): its `Format` property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextureFormat {
    /// 8-bit indices into the texture's `Palette`. The default.
    P8,
    Rgba7,
    Rgb16,
    Dxt1,
    Rgb8,
    /// 8 bits each of blue, green, red and alpha (`FColor`'s layout).
    Rgba8,
    NoData,
    Dxt3,
    Dxt5,
    /// 8-bit luminance.
    L8,
    /// 16-bit greyscale.
    G16,
    RrrGggBbb,
    /// A value the engine doesn't define.
    Unknown(u8),
}

impl TextureFormat {
    /// The format whose value is `value`.
    pub fn from_byte(value: u8) -> TextureFormat {
        use TextureFormat::*;
        match value {
            0x00 => P8,
            0x01 => Rgba7,
            0x02 => Rgb16,
            0x03 => Dxt1,
            0x04 => Rgb8,
            0x05 => Rgba8,
            0x06 => NoData,
            0x07 => Dxt3,
            0x08 => Dxt5,
            0x09 => L8,
            0x0A => G16,
            0x0B => RrrGggBbb,
            other => Unknown(other),
        }
    }

    /// Its name in the engine, `TEXF_P8`, or its value if it has none.
    pub fn name(self) -> String {
        use TextureFormat::*;
        let name = match self {
            P8 => "P8",
            Rgba7 => "RGBA7",
            Rgb16 => "RGB16",
            Dxt1 => "DXT1",
            Rgb8 => "RGB8",
            Rgba8 => "RGBA8",
            NoData => "NODATA",
            Dxt3 => "DXT3",
            Dxt5 => "DXT5",
            L8 => "L8",
            G16 => "G16",
            RrrGggBbb => "RRRGGGBBB",
            Unknown(value) => return format!("format {}", value),
        };
        format!("TEXF_{}", name)
    }

    /// Whether the renderer can upload it (`FD3D9Texture::Cache`): P8 and
    /// G16 are converted to RGBA8, and the DXT formats and RGBA8 are as they
    /// are. Every other has no Direct3D format (`D3DFMT_UNKNOWN`), including
    /// `L8`, which the engine has a size for and nothing makes.
    pub fn is_uploadable(self) -> bool {
        matches!(
            self,
            TextureFormat::P8
                | TextureFormat::Rgba8
                | TextureFormat::G16
                | TextureFormat::Dxt1
                | TextureFormat::Dxt3
                | TextureFormat::Dxt5
        )
    }

    /// Whether it's compressed in DXT blocks (`IsDXTC`).
    pub fn is_dxt(self) -> bool {
        matches!(
            self,
            TextureFormat::Dxt1 | TextureFormat::Dxt3 | TextureFormat::Dxt5
        )
    }
}

impl TextureFormat {
    /// The bytes of a mipmap of `u` by `v` pixels in this format, as
    /// `GetBytesPerPixel` and the renderer's upload work them out
    /// (`Engine/Inc/UnRenderResource.h`, `D3D9Drv/Src/D3D9Resource.cpp`): DXT
    /// is in blocks of 4 by 4 pixels, so a side under 4 counts as 4. `None`
    /// for a format the engine has no size for (`GetBytesPerPixel` knows
    /// none for `NODATA` and `RRRGGGBBB`).
    pub fn mip_bytes(self, u: i32, v: i32) -> Option<usize> {
        let (u, v) = (u.max(1) as usize, v.max(1) as usize);
        let blocks = u.max(4) * v.max(4);
        let per_pixel = match self {
            TextureFormat::P8 | TextureFormat::L8 => 1,
            TextureFormat::Rgb16 | TextureFormat::G16 => 2,
            TextureFormat::Rgb8 => 3,
            TextureFormat::Rgba7 | TextureFormat::Rgba8 => 4,
            TextureFormat::Dxt1 => return Some(blocks / 2),
            TextureFormat::Dxt3 | TextureFormat::Dxt5 => return Some(blocks),
            _ => return None,
        };
        Some(u * v * per_pixel)
    }
}

/// What a texture's tagged properties say about it, which its mipmaps have
/// to agree with ([`Texture::problems`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureSpec {
    pub format: TextureFormat,
    pub u_size: i32,
    pub v_size: i32,
    pub u_bits: u8,
    pub v_bits: u8,
    pub u_clamp: i32,
    pub v_clamp: i32,
    /// Whether it has a `Palette`.
    pub has_palette: bool,
}

impl Texture {
    /// What's wrong with a texture that has these properties, by what the
    /// engine does with it (`UTexture::Init`, `UTexture::PostLoad`, and the
    /// renderer's upload in `D3D9Drv/Src/D3D9Resource.cpp`); empty if
    /// nothing is. Each is something that makes the engine fail, draw wrong,
    /// or change the texture when it loads:
    ///
    /// - the format has no way to be uploaded ([`TextureFormat::is_uploadable`]);
    /// - a size isn't a power of two (`UTexture::Init` checks), or its bits
    ///   aren't its logarithm;
    /// - there are no mipmaps, or a mipmap isn't half the one before it
    ///   (down to 1) or doesn't hold the bytes its format needs;
    /// - a clamp is outside `0..=size` (`PostLoad` changes it);
    /// - a palette with a format other than P8 (`PostLoad` drops it), or
    ///   none with P8 (it makes a grey one).
    ///
    /// (A mipmap after the first may be empty; see the code.)
    ///
    /// A chain that stops before 1 by 1 is fine: the renderer uploads the
    /// levels there are (`NumMips`), as the corpus's textures with a last
    /// mipmap of 4 by 4, or 32 by 32, show.
    pub fn problems(&self, spec: &TextureSpec) -> Vec<String> {
        let mut problems = Vec::new();
        let power_of_two = |size: i32| size > 0 && size & (size - 1) == 0;
        let bits = |size: i32| size.max(1).ilog2() as u8;
        for (side, size, declared) in [
            ("U", spec.u_size, spec.u_bits),
            ("V", spec.v_size, spec.v_bits),
        ] {
            if !power_of_two(size) {
                problems.push(format!("{}Size {} isn't a power of two", side, size));
            } else if bits(size) != declared {
                problems.push(format!(
                    "{}Bits is {}, but {}Size {} is 2^{}",
                    side,
                    declared,
                    side,
                    size,
                    bits(size)
                ));
            }
        }
        for (side, clamp, size) in [
            ("U", spec.u_clamp, spec.u_size),
            ("V", spec.v_clamp, spec.v_size),
        ] {
            if clamp < 0 || clamp > size {
                problems.push(format!(
                    "{}Clamp {} isn't between 0 and {}Size {}",
                    side, clamp, side, size
                ));
            }
        }
        if !spec.format.is_uploadable() {
            problems.push(format!(
                "{} can't be uploaded by the renderer",
                spec.format.name()
            ));
        }
        match (spec.format, spec.has_palette) {
            (TextureFormat::P8, false) => {
                problems.push("a P8 texture has no palette (the engine makes a grey one)".into())
            }
            (TextureFormat::P8, true) => {}
            (_, true) => problems.push(format!(
                "a {} texture has a palette (the engine drops it)",
                spec.format.name()
            )),
            (_, false) => {}
        }
        if self.mips.is_empty() {
            problems.push("it has no mipmaps".into());
        }
        for (i, mip) in self.mips.iter().enumerate() {
            let expected = (
                (spec.u_size >> i.min(31)).max(1),
                (spec.v_size >> i.min(31)).max(1),
            );
            if (mip.u_size, mip.v_size) != expected {
                problems.push(format!(
                    "mipmap {} is {} by {}, not {} by {}",
                    i, mip.u_size, mip.v_size, expected.0, expected.1
                ));
            } else if (mip.u_bits, mip.v_bits) != (bits(expected.0), bits(expected.1)) {
                problems.push(format!(
                    "mipmap {}'s bits are {} and {}, not {} and {}",
                    i,
                    mip.u_bits,
                    mip.v_bits,
                    bits(expected.0),
                    bits(expected.1)
                ));
            }
            // A mipmap below the first may be empty: `GetTextureData` skips
            // one with no data (logging that the texture is corrupted) and
            // the level stays as Direct3D made it, which only shows when
            // it's drawn. Darkest Hour's textures have such levels: 259 of
            // 10,627, the ones that end smaller than a DXT block, and two
            // others that end 1 by 1.
            let empty_ok = i > 0 && mip.data.items.is_empty();
            if let Some(bytes) = spec.format.mip_bytes(mip.u_size, mip.v_size)
                && mip.data.items.len() != bytes
                && !empty_ok
            {
                problems.push(format!(
                    "mipmap {} has {} bytes, but {} by {} in {} needs {}",
                    i,
                    mip.data.items.len(),
                    mip.u_size,
                    mip.v_size,
                    spec.format.name(),
                    bytes
                ));
            }
        }
        problems
    }
}

/// A colour (`FColor`), serialized red, green, blue, alpha.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Serialize for Color {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        ar.u8(&mut self.r, "colour")?;
        ar.u8(&mut self.g, "colour")?;
        ar.u8(&mut self.b, "colour")?;
        ar.u8(&mut self.a, "colour")
    }
}

/// The first version whose palettes store their colours' alpha.
pub const PALETTE_ALPHA_VERSION: u16 = 66;

/// A palette's native data (`UPalette::Serialize`), after its tagged
/// properties: its colours.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Palette {
    pub colors: Vec<Color>,
}

impl Serialize for Palette {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        ar.array_of(&mut self.colors, "palette's colours")?;
        // Before version 66, the engine makes every colour opaque.
        if ar.is_loading() && ar.version() < PALETTE_ALPHA_VERSION {
            for color in &mut self.colors {
                color.a = 255;
            }
        }
        Ok(())
    }
}

/// A sound's native data, after its tagged properties.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sound {
    /// The format of `data`, such as `WAV`.
    pub file_type: NameRef,
    /// From licensee version 2.
    pub likelihood: Option<f32>,
    /// The sound file.
    pub data: LazyArray<u8>,
}

impl Serialize for Sound {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        ar.name(&mut self.file_type, "sound")?;
        if ar.licensee_version() >= 2 {
            ar.f32(self.likelihood.get_or_insert(0.0), "sound")?;
        }
        self.data.serialize(ar)
    }
}

/// The licensee version from which a sound group stores its sounds, rather
/// than the package they're in.
pub const SOUND_GROUP_SOUNDS_LICENSEE_VERSION: u16 = 0x1B;

/// A sound group's native data (`USoundGroup::Serialize`), after its tagged
/// properties. It doesn't start with a sound's: the engine skips
/// `USound::Serialize`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundGroup {
    /// Before licensee version [`SOUND_GROUP_SOUNDS_LICENSEE_VERSION`]: the
    /// package its sounds are in.
    pub package: Option<FString>,
    /// From licensee version [`SOUND_GROUP_SOUNDS_LICENSEE_VERSION`]: its
    /// sounds.
    pub sounds: Option<Vec<ObjectRef>>,
}

impl Serialize for SoundGroup {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        if ar.licensee_version() < SOUND_GROUP_SOUNDS_LICENSEE_VERSION {
            self.package
                .get_or_insert_with(FString::default)
                .serialize(ar)
        } else {
            ar.array_of(
                self.sounds.get_or_insert_with(Vec::new),
                "sound group's sounds",
            )
        }
    }
}

/// `UProceduralSound`'s native data, after its tagged properties
/// (`UProceduralSound::Serialize`): a sound that varies another. It doesn't
/// start with a sound's data: the engine skips `USound::Serialize` and
/// writes `Likelihood` itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProceduralSound {
    pub likelihood: f32,
    pub base_sound: ObjectRef,
    pub pitch_modification: f32,
    pub volume_modification: f32,
    pub pitch_variance: f32,
    pub volume_variance: f32,
}
fields!(ProceduralSound {
    likelihood,
    base_sound,
    pitch_modification,
    volume_modification,
    pitch_variance,
    volume_variance
});

/// The first licensee version with fonts' characters and textures as they
/// are now. Before it, a font had pages, which the engine converts when it
/// reads one, so what it saves differs from what it read.
pub const FONT_LICENSEE_VERSION: u16 = 0x1D;

/// The first version with a character remap.
pub const FONT_REMAP_VERSION: u16 = 69;

/// A glyph of a font (`FFontCharacter`, `Engine/Inc/UnTex.h`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FontCharacter {
    pub start_u: i32,
    pub start_v: i32,
    pub u_size: i32,
    pub v_size: i32,
    pub texture_index: u8,
}
fields!(FontCharacter {
    start_u,
    start_v,
    u_size,
    v_size,
    texture_index
});

/// A pair of the character remap (`TMap<TCHAR,TCHAR>`'s `TPair`): a
/// character, and the glyph used for it. `TCHAR` is 16 bits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RemappedCharacter {
    pub character: u16,
    pub glyph: u16,
}
fields!(RemappedCharacter { character, glyph });

/// `UFont`'s native data, after its tagged properties (`UFont::Serialize`,
/// `Engine/Src/UnFont.cpp`): glyphs in textures.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Font {
    pub characters: Vec<FontCharacter>,
    pub textures: Vec<ObjectRef>,
    pub kerning: i32,
    /// From version [`FONT_REMAP_VERSION`]: which glyph each character
    /// (in the order of the map's pairs) uses.
    pub remap: Vec<RemappedCharacter>,
    /// From version [`FONT_REMAP_VERSION`]: whether `remap` is used.
    pub is_remapped: i32,
}

impl Serialize for Font {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        if ar.licensee_version() < FONT_LICENSEE_VERSION {
            return Err(Error::InvalidData {
                offset: ar.pos(),
                reason: format!(
                    "fonts before licensee version {} aren't read: the engine converts them when it reads them",
                    FONT_LICENSEE_VERSION
                ),
            });
        }
        self.characters.serialize(ar)?;
        self.textures.serialize(ar)?;
        ar.i32(&mut self.kerning, "font")?;
        if ar.version() >= FONT_REMAP_VERSION {
            self.remap.serialize(ar)?;
            ar.i32(&mut self.is_remapped, "font")?;
        }
        Ok(())
    }
}
