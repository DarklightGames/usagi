//! Reading the image files UnrealEd imports textures from, as its texture
//! factory reads them (`UTextureFactory::FactoryCreateBinary`,
//! `Editor/Src/UnEdFact.cpp:2074`): PCX and BMP ([`PcxReader`],
//! [`BmpReader`]), and TGA as the factory reads it ([`texture_factory`]),
//! which differs from [`TgaReader`](crate::TgaReader).
//!
//! What they make is what the engine makes, quirks included: a 24-bit PCX
//! has no alpha (its pixels' alpha is 0, as `UTexture::Init` clears them),
//! and the factory's TGA rows are always read from the bottom.

use usagi_pkg::{Color, TextureFormat};

use crate::{Image, Level, Reader, Unusable};

/// `NUM_PAL_COLORS`: a palette has 256 colours.
const PALETTE_COLORS: usize = 256;

/// The size of `FPCXFileHeader`.
const PCX_HEADER: usize = 128;

/// The sizes of `FBitmapFileHeader` and `FBitmapInfoHeader`.
const BMP_FILE_HEADER: usize = 14;
const BMP_INFO_HEADER: usize = 40;

/// The size of `FTGAFileHeader`.
const TGA_HEADER: usize = 18;

fn short() -> Unusable {
    Unusable::Malformed("it ends before its last pixel".to_string())
}

/// Whether `size` is a size the factory takes: more than 0 and a power of
/// two (the factory tests `size & (size - 1)`, which 0 passes, but no
/// texture can be 0 pixels wide).
fn power_of_two(width: i64, height: i64) -> Result<(usize, usize), Unusable> {
    let ok = |size: i64| size > 0 && size & (size - 1) == 0;
    if ok(width) && ok(height) {
        Ok((width as usize, height as usize))
    } else {
        Err(Unusable::Malformed(format!(
            "it's {}×{}: texture dimensions are not powers of two",
            width, height
        )))
    }
}

fn one_level(format: TextureFormat, width: usize, height: usize, data: Vec<u8>) -> Image {
    Image {
        format,
        levels: vec![Level {
            width,
            height,
            data,
        }],
        palette: Vec::new(),
    }
}

/// Reads PCX files as UnrealEd's texture factory does: an 8-bit image with
/// one plane is `P8`, with the 256 colours at the end of the file as its
/// palette (each opaque); one with three planes is `RGBA8`, whose alpha is
/// 0. The pixels are run-length decoded as one stream for an 8-bit image,
/// whatever each line's length says, and line by line for three planes,
/// reading as many bytes of each plane as the image is wide.
#[derive(Debug, Clone, Copy, Default)]
pub struct PcxReader;

impl Reader<Image> for PcxReader {
    fn extension(&self) -> &'static str {
        "pcx"
    }

    /// # Errors
    ///
    /// [`Unusable::Unsupported`] for a file that isn't a PCX file
    /// (`Manufacturer` isn't 10) and for a number of planes and bits other
    /// than those above; [`Unusable::Malformed`] for a size that isn't a
    /// power of two on each side, and a file that ends before its pixels
    /// or palette do.
    fn read(&self, file: &[u8]) -> Result<Image, Unusable> {
        let Some(header) = file.get(..PCX_HEADER).filter(|h| h[0] == 10) else {
            return Err(Unusable::Unsupported("it isn't a PCX file".to_string()));
        };
        let word = |at: usize| i64::from(u16::from_le_bytes([header[at], header[at + 1]]));
        let (bits, planes) = (header[3], header[65]);
        let (width, height) = power_of_two(word(8) + 1 - word(4), word(10) + 1 - word(6))?;
        let mut data = file[PCX_HEADER..].iter().copied();
        let mut next = || data.next().ok_or_else(short);
        match (planes, bits) {
            (1, 8) => {
                let mut pixels = Vec::with_capacity(width * height);
                while pixels.len() < width * height {
                    let byte = next()?;
                    if byte & 0xC0 == 0xC0 {
                        let run = usize::from(byte & 0x3F);
                        let color = next()?;
                        let run = run.min(width * height - pixels.len());
                        pixels.extend(std::iter::repeat_n(color, run));
                    } else {
                        pixels.push(byte);
                    }
                }
                let palette = file
                    .len()
                    .checked_sub(PALETTE_COLORS * 3)
                    .filter(|&at| at >= PCX_HEADER)
                    .ok_or_else(|| Unusable::Malformed("it has no palette".to_string()))?;
                let mut image = one_level(TextureFormat::P8, width, height, pixels);
                image.palette = file[palette..]
                    .chunks_exact(3)
                    .map(|c| Color {
                        r: c[0],
                        g: c[1],
                        b: c[2],
                        a: 255,
                    })
                    .collect();
                Ok(image)
            }
            (3, 8) => {
                let bytes_per_line = word(66) as usize;
                let count = bytes_per_line.min(width);
                let mut out = vec![0; width * height * 4];
                for line in 0..height {
                    // A run can go on into the next plane, not the next line.
                    let (mut overflow, mut color) = (0, 0);
                    for plane in (0..3).rev() {
                        let mut x = 0;
                        while x < count {
                            let run = if overflow == 0 {
                                color = next()?;
                                if color & 0xC0 == 0xC0 {
                                    let length = usize::from(color & 0x3F);
                                    let run = length.min(count - x);
                                    overflow = length - run;
                                    color = next()?;
                                    run
                                } else {
                                    1
                                }
                            } else {
                                let run = overflow.min(count - x);
                                overflow -= run;
                                run
                            };
                            for k in x..x + run {
                                out[(line * width + k) * 4 + plane] = color;
                            }
                            x += run;
                        }
                    }
                }
                Ok(one_level(TextureFormat::Rgba8, width, height, out))
            }
            _ => Err(Unusable::Unsupported(format!(
                "PCX uses an unsupported format ({}/{})",
                planes, bits
            ))),
        }
    }
}

/// Reads BMP files as UnrealEd's texture factory does: uncompressed, with
/// rows from the bottom, an 8-bit image as `P8` with its palette (opaque,
/// unless a colour of it has alpha: then every colour keeps its own), a
/// 24-bit one as opaque `RGBA8`, and a 16-bit one as `G16`. Rows of 8 and
/// 24 bits are padded to 4 bytes; 16-bit rows aren't.
#[derive(Debug, Clone, Copy, Default)]
pub struct BmpReader;

impl Reader<Image> for BmpReader {
    fn extension(&self) -> &'static str {
        "bmp"
    }

    /// # Errors
    ///
    /// [`Unusable::Unsupported`] for a file that isn't a BMP file, a
    /// compressed one, and other bit depths; [`Unusable::Malformed`] for a
    /// size that isn't a power of two on each side (or a negative height:
    /// rows from the top), and a file that ends before its pixels do.
    fn read(&self, file: &[u8]) -> Result<Image, Unusable> {
        let headers = BMP_FILE_HEADER + BMP_INFO_HEADER;
        let Some(header) = file.get(..headers).filter(|h| h.starts_with(b"BM")) else {
            return Err(Unusable::Unsupported("it isn't a BMP file".to_string()));
        };
        let u16_at = |at: usize| u16::from_le_bytes([header[at], header[at + 1]]);
        let u32_at = |at: usize| {
            u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]])
        };
        let offset = u32_at(10) as usize;
        let (width, height) =
            power_of_two(i64::from(u32_at(18) as i32), i64::from(u32_at(22) as i32))?;
        let (planes, bits, compression, used) = (u16_at(26), u16_at(28), u32_at(30), u32_at(46));
        if compression != 0 {
            return Err(Unusable::Unsupported(
                "RLE compression of BMP images not supported".to_string(),
            ));
        }
        // Row `y` from the bottom, `length` bytes of rows `stride` apart.
        let row = |y: usize, stride: usize, length: usize| {
            file.get(offset + y * stride..)
                .and_then(|rest| rest.get(..length))
                .ok_or_else(short)
        };
        let align = |n: usize| n.div_ceil(4) * 4;
        match (planes, bits) {
            (1, 8) => {
                let count = match used {
                    0 => PALETTE_COLORS,
                    used => (used as usize).min(PALETTE_COLORS),
                };
                let entries = file
                    .get(headers..headers + count * 4)
                    .ok_or_else(|| Unusable::Malformed("it ends in its palette".to_string()))?;
                let alpha = entries.chunks_exact(4).any(|c| c[3] != 0);
                let mut palette: Vec<Color> = entries
                    .chunks_exact(4)
                    .map(|c| Color {
                        r: c[2],
                        g: c[1],
                        b: c[0],
                        a: if alpha { c[3] } else { 255 },
                    })
                    .collect();
                palette.resize(
                    PALETTE_COLORS,
                    Color {
                        r: 0,
                        g: 0,
                        b: 0,
                        a: 255,
                    },
                );
                let mut pixels = vec![0; width * height];
                for y in 0..height {
                    let at = (height - 1 - y) * width;
                    pixels[at..at + width].copy_from_slice(row(y, align(width), width)?);
                }
                let mut image = one_level(TextureFormat::P8, width, height, pixels);
                image.palette = palette;
                Ok(image)
            }
            (1, 24) => {
                let mut out = vec![0; width * height * 4];
                for y in 0..height {
                    let source = row(y, align(width * 3), width * 3)?;
                    let at = (height - 1 - y) * width * 4;
                    for (x, bgr) in source.chunks_exact(3).enumerate() {
                        out[at + x * 4..at + x * 4 + 4]
                            .copy_from_slice(&[bgr[0], bgr[1], bgr[2], 255]);
                    }
                }
                Ok(one_level(TextureFormat::Rgba8, width, height, out))
            }
            (1, 16) => {
                let mut out = vec![0; width * height * 2];
                for y in 0..height {
                    let at = (height - 1 - y) * width * 2;
                    out[at..at + width * 2].copy_from_slice(row(y, width * 2, width * 2)?);
                }
                Ok(one_level(TextureFormat::G16, width, height, out))
            }
            _ => Err(Unusable::Unsupported(format!(
                "BMP uses an unsupported format ({}/{})",
                planes, bits
            ))),
        }
    }
}

/// The image UnrealEd's texture factory makes of a file whose extension is
/// `file_type` (in any case): a BMP or PCX file as [`BmpReader`] and
/// [`PcxReader`] read it, and a TGA file as the factory reads one, which
/// isn't as [`TgaReader`](crate::TgaReader) does: only uncompressed (type
/// 2) and run-length encoded (type 10) true colour, of 16 bits (`G16`), 24
/// (opaque `RGBA8`) and 32 (`RGBA8`), each with its rows from the bottom
/// whatever its descriptor says. A TGA's size isn't checked here: `TEXTURE
/// IMPORT` refuses one that isn't a power of two after.
///
/// # Errors
///
/// [`Unusable::Unsupported`] for a file whose extension and contents
/// aren't one of those ("Bad image format for texture import", as the
/// factory says; it takes DDS and Unreal Painter's UPT files too, which
/// aren't supported here), and what the readers refuse.
pub fn texture_factory(file_type: &str, file: &[u8]) -> Result<Image, Unusable> {
    let is = |extension: &str| file_type.eq_ignore_ascii_case(extension);
    if is("bmp") && file.len() >= BMP_FILE_HEADER + BMP_INFO_HEADER && file.starts_with(b"BM") {
        BmpReader.read(file)
    } else if is("pcx") && file.len() >= PCX_HEADER && file[0] == 10 {
        PcxReader.read(file)
    } else if is("tga") && file.len() >= TGA_HEADER {
        factory_tga(file)
    } else {
        Err(Unusable::Unsupported(
            "Bad image format for texture import".to_string(),
        ))
    }
}

/// A TGA file as the texture factory reads one (see [`texture_factory`]).
fn factory_tga(file: &[u8]) -> Result<Image, Unusable> {
    let word = |at: usize| usize::from(u16::from_le_bytes([file[at], file[at + 1]]));
    let (kind, bits) = (file[2], file[16]);
    let (width, height) = (word(12), word(14));
    let size = match (kind, bits) {
        (2 | 10, 16) => 2,
        (2 | 10, 24) => 3,
        (2 | 10, 32) => 4,
        (2, _) => {
            return Err(Unusable::Unsupported(format!(
                "TGA uses an unsupported bit-depth: {}",
                bits
            )));
        }
        (10, _) => {
            return Err(Unusable::Unsupported(format!(
                "TGA uses an unsupported rle-compressed bit-depth: {}",
                bits
            )));
        }
        _ => {
            return Err(Unusable::Unsupported(format!(
                "TGA is an unsupported type: {}",
                kind
            )));
        }
    };
    // The colour map is skipped, `(ColorMapEntrySize + 4) / 8` bytes for
    // each entry.
    let map = (usize::from(file[7]) + 4) / 8 * word(5);
    let start = TGA_HEADER + usize::from(file[0]) + map;
    let mut data = file.get(start..).unwrap_or_default();
    let count = width * height;
    // The pixels in the file's order, `size` bytes each.
    let pixels = if kind == 10 {
        let mut pixels = Vec::with_capacity(count * size);
        while pixels.len() < count * size {
            let (&packet, rest) = data.split_first().ok_or_else(short)?;
            let run = usize::from(packet & 0x7F) + 1;
            let (repeated, length) = if packet & 0x80 != 0 {
                (run, 1)
            } else {
                (1, run)
            };
            let run_data = rest.get(..length * size).ok_or_else(short)?;
            for _ in 0..repeated {
                pixels.extend(run_data);
            }
            data = &rest[length * size..];
        }
        pixels.truncate(count * size);
        pixels
    } else {
        data.get(..count * size).ok_or_else(short)?.to_vec()
    };
    let (format, out_size) = match size {
        2 => (TextureFormat::G16, 2),
        _ => (TextureFormat::Rgba8, 4),
    };
    let mut out = vec![0; count * out_size];
    for (i, pixel) in pixels.chunks_exact(size).enumerate() {
        // The first row in the file is the bottom one.
        let (x, y) = (i % width, height - 1 - i / width);
        let at = (y * width + x) * out_size;
        match size {
            3 => out[at..at + 4].copy_from_slice(&[pixel[0], pixel[1], pixel[2], 255]),
            _ => out[at..at + out_size].copy_from_slice(pixel),
        }
    }
    Ok(one_level(format, width, height, out))
}
