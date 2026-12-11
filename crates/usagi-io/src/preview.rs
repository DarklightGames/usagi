//! What an object looks like: a picture of it, and a line about it, for a
//! tool to show (the language server's hover). One system for every kind
//! of object: each kind that has a preview is a row of [`PREVIEWERS`], its
//! class and a function that makes the picture, as an [`Image`]. A texture's
//! is its pixels; a mesh's would be a render of it.

use std::sync::Arc;

use usagi_pkg::{Package, Packages};

use crate::{Image, Unusable};

/// A preview of an object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    /// What it is, in a line: `TEXF_DXT1, 1024×1024, 11 mipmaps`.
    pub about: String,
    /// Its picture, no taller than was asked for.
    pub image: Image,
}

/// The object a preview is made of: export `export` of `package`, with
/// the game's `packages`, where what it refers to (a texture's palette) is
/// found.
pub struct Object<'a> {
    pub packages: &'a Packages,
    pub package: &'a Arc<Package>,
    pub export: usize,
}

/// How to preview the objects of one class.
pub struct Previewer {
    /// The class's path, `Engine.Texture`. Only that class's objects, not a
    /// subclass's, whose native data isn't the class's alone (a `Cubemap`'s
    /// isn't a texture's).
    pub class: &'static str,
    /// The preview of an object of the class, its picture no taller than
    /// `height` pixels.
    pub preview: fn(&Object, usize) -> Result<Preview, Unusable>,
}

/// Every class that has a preview. Add a kind of object with a row.
pub const PREVIEWERS: &[Previewer] = &[Previewer {
    class: "Engine.Texture",
    preview: texture,
}];

/// The previewer of export `export`'s class, if it has one.
pub fn previewer(package: &Package, export: usize) -> Option<&'static Previewer> {
    let class = package.full_path(package.exports()[export].class)?;
    (PREVIEWERS.iter()).find(|p| p.class.eq_ignore_ascii_case(&class))
}

/// The preview of export `export` of `package`, its picture no taller than
/// `height` pixels; `None` if its class has none.
///
/// # Errors
///
/// [`Unusable`] if the object can't be shown, and why.
pub fn preview(
    packages: &Packages,
    package: &Arc<Package>,
    export: usize,
    height: usize,
) -> Option<Result<Preview, Unusable>> {
    let previewer = previewer(package, export)?;
    let object = Object {
        packages,
        package,
        export,
    };
    Some((previewer.preview)(&object, height))
}

/// A texture's: its largest mipmap no taller than `height`
/// ([`Image::thumbnail`]), and its format, size and mipmaps.
fn texture(object: &Object, height: usize) -> Result<Preview, Unusable> {
    let image = Image::from_texture_object(object.packages, object.package, object.export)?;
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
    Ok(Preview {
        about,
        image: image.thumbnail(height),
    })
}
