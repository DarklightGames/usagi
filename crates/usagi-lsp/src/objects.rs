//! Hovering over an object's path (`Texture'Pkg.Walls.Brick'`): the
//! object it stands for, from the game's packages, and a texture's
//! picture, as a PNG in the Markdown (a `data:` URI, which editors show
//! where they'd show no file of the server's).

use std::path::Path;

use usagi_io::{Image, PngWriter, Writer};
use usagi_pkg::ObjectRef;

use crate::library::Library;

/// The tallest a texture's picture is, in pixels, so that the hover needn't
/// scroll.
pub const PICTURE_HEIGHT: usize = 128;

/// The longest Markdown VS Code renders: it cuts the rest
/// (`preprocessMarkdownString`, `src/vs/base/browser/markdownRenderer.ts`),
/// which would leave the picture's link as text.
const MARKDOWN_LIMIT: usize = 100_000;

/// The objects listed when a reference stands for several.
const LISTED: usize = 10;

/// What a hover over a reference of class `class` to `path` shows, in the
/// game the folder `dir` is in: the object it stands for, with a texture's
/// picture, or the objects it may stand for. `None` if it stands for none,
/// or the game can't be found.
pub fn hover(library: &mut Library, dir: &Path, class: &str, path: &str) -> Option<String> {
    let (found, packages) = library.objects(dir, class, path)?;
    let full = |scope: &usagi_pkg::Scope| {
        let package = &scope.package;
        let export = &package.exports()[scope.export];
        let path = (package.full_path(ObjectRef::Export(scope.export))).unwrap_or_default();
        (package.class_name(export).to_string(), path)
    };
    match found.as_slice() {
        [] => None,
        [scope] => {
            let (class, path) = full(scope);
            let mut markdown = format!("{class} `{path}`");
            if class.eq_ignore_ascii_case("Texture") {
                markdown.push_str("\n\n");
                match Image::from_texture_object(packages, &scope.package, scope.export) {
                    Ok(image) => markdown.push_str(&picture(&image, &path)),
                    Err(why) => markdown.push_str(&format!("*Can't be shown: {why}.*")),
                }
            }
            Some(markdown)
        }
        several => {
            let mut markdown = format!(
                "Matches {} objects, and UCC takes whichever it loaded last:\n",
                several.len()
            );
            for scope in several.iter().take(LISTED) {
                let (class, path) = full(scope);
                markdown.push_str(&format!("\n- {class} `{path}`"));
            }
            if several.len() > LISTED {
                markdown.push_str(&format!("\n- and {} more", several.len() - LISTED));
            }
            Some(markdown)
        }
    }
}

/// A texture's format and size, and its picture, no taller than
/// [`PICTURE_HEIGHT`], and smaller still if the Markdown would be too long
/// to render.
fn picture(image: &Image, path: &str) -> String {
    let level = &image.levels[0];
    let mipmaps = image.levels.len();
    let about = format!(
        "{}, {}×{}, {} mipmap{}",
        image.format.name(),
        level.width,
        level.height,
        mipmaps,
        if mipmaps == 1 { "" } else { "s" }
    );
    // The alt text is the object's name, without what Markdown would take
    // as the end of it.
    let alt = path
        .rsplit('.')
        .next()
        .unwrap_or(path)
        .replace([']', '['], "");
    // What comes before the picture is a line or two.
    let room = MARKDOWN_LIMIT.saturating_sub(about.len() + path.len() + alt.len() + 64);
    let picture = format!(
        "![{alt}](data:image/png;base64,{})",
        base64_png(image, PICTURE_HEIGHT, room)
    );
    format!("{about}\n\n{picture}")
}

/// `image`'s picture as a PNG in base 64, no taller than `height`, and
/// halved in height again for as long as it's longer than `room`: always a
/// picture, if only a pixel tall.
fn base64_png(image: &Image, height: usize, room: usize) -> String {
    let mut height = height.max(1);
    loop {
        let mut png = Vec::new();
        PngWriter
            .write(&image.thumbnail(height), &mut png)
            .expect("PNG holds any image");
        let text = base64(&png);
        if text.len() <= room || height == 1 {
            return text;
        }
        height /= 2;
    }
}

/// `bytes` in base 64, as a `data:` URI takes them (RFC 4648, padded).
fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(DIGITS[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An `RGBA8` image of noise, `width`×`height`, with no mipmaps.
    fn noise(width: usize, height: usize) -> Image {
        let mut seed = 1u32;
        let data = (0..width * height * 4)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (seed >> 16) as u8
            })
            .collect();
        Image {
            format: usagi_pkg::TextureFormat::Rgba8,
            levels: vec![usagi_io::Level {
                width,
                height,
                data,
            }],
            palette: Vec::new(),
        }
    }

    /// The size of a PNG in base 64, from its header.
    fn size(text: &str) -> (u32, u32) {
        let digit = |c: u8| {
            let digits = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            digits.iter().position(|&d| d == c).unwrap() as u32
        };
        // The width and height are bytes 16 to 23: digits 0 to 31 hold 0 to 23.
        let bits: Vec<u8> = (text.as_bytes()[..32].chunks(4))
            .flat_map(|c| {
                let n = c.iter().fold(0, |n, &d| n << 6 | digit(d));
                [(n >> 16) as u8, (n >> 8) as u8, n as u8]
            })
            .collect();
        let int = |at: usize| u32::from_be_bytes(bits[at..at + 4].try_into().unwrap());
        (int(16), int(20))
    }

    #[test]
    fn a_picture_too_long_to_render_is_made_smaller_until_it_isnt() {
        let image = noise(64, 64);
        // Noise doesn't compress: 64×64 takes about 22,000 digits.
        assert_eq!(size(&base64_png(&image, 128, 100_000)), (64, 64));
        let smaller = base64_png(&image, 128, 10_000);
        assert!(smaller.len() <= 10_000);
        assert_eq!(size(&smaller), (32, 32));
        // At a pixel tall, it's shown however long it is.
        assert_eq!(size(&base64_png(&image, 128, 0)), (1, 1));
    }

    #[test]
    fn base64_is_padded() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xFF, 0xFE]), "//4=");
    }
}
