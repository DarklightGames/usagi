//! Hovering over an object's path (`Texture'Pkg.Walls.Brick'`): the
//! object it stands for, from the game's packages, and a texture's
//! picture, as a PNG in the Markdown (a `data:` URI, which editors show
//! where they'd show no file of the server's).

use std::path::Path;

use usagi_io::{Image, PngWriter, Writer};
use usagi_pkg::ObjectRef;

use crate::library::Library;

/// The largest a texture's picture is, in pixels, across and down.
pub const PICTURE_SIZE: usize = 256;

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

/// A texture's format and size, and its picture, no larger than
/// [`PICTURE_SIZE`] either way.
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
    let mut png = Vec::new();
    PngWriter
        .write(&image.thumbnail(PICTURE_SIZE), &mut png)
        .expect("PNG holds any image");
    // The alt text is the object's name, without what Markdown would take
    // as the end of it.
    let alt = path
        .rsplit('.')
        .next()
        .unwrap_or(path)
        .replace([']', '['], "");
    format!(
        "{about}\n\n![{alt}](data:image/png;base64,{})",
        base64(&png)
    )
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
