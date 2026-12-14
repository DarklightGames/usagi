//! `usagi pkg import-texture`: adding a texture to a package
//! (`usagi_io::import_texture`).

use std::fs;
use std::io::Write;
use std::sync::Arc;

use usagi_io::{
    DdsReader, Image, Reader, TextureOptions, TgaReader, Transparency, import_texture as import,
};
use usagi_pkg::{Package, PackageEditor, Packages};
use usagi_runtime::CompiledClasses;

use crate::cli::{PkgImportTextureArgs, TransparencyArg};

/// The object's path within the package: without a class (`Texture'...'`) or
/// the package's own name.
///
/// # Errors
///
/// If it has a class that isn't `Texture`.
fn within(package: &str, object: &str) -> Result<String, String> {
    let path = match object.split_once('\'') {
        Some((class, rest)) => {
            if !class.eq_ignore_ascii_case("Texture") {
                return Err(format!(
                    "{}: a texture is of class Texture, not {}",
                    object, class
                ));
            }
            rest.strip_suffix('\'').unwrap_or(rest)
        }
        None => object,
    };
    Ok(match path.split_once('.') {
        Some((first, rest)) if first.eq_ignore_ascii_case(package) => rest.to_string(),
        _ => path.to_string(),
    })
}

/// `usagi pkg import-texture`: adds the texture, writes the package, and
/// says what it did.
///
/// # Errors
///
/// Why the image can't be read or made a texture, or the package can't be
/// changed or written.
pub fn import_texture(args: &PkgImportTextureArgs, out: &mut impl Write) -> Result<(), String> {
    let file = |path: &std::path::Path| format!("{}: ", path.display());
    let bytes = fs::read(&args.image).map_err(|e| format!("{}{}", file(&args.image), e))?;
    let extension = args
        .image
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let image: Image = match extension.as_deref() {
        Some("tga") => TgaReader.read(&bytes),
        Some("dds") => DdsReader.read(&bytes),
        _ => {
            return Err(format!(
                "{}the image has to be a .tga or .dds file",
                file(&args.image)
            ));
        }
    }
    .map_err(|e| format!("{}{}", file(&args.image), e))?;

    let package = Package::read(&args.path).map_err(|e| format!("{}{}", file(&args.path), e))?;
    let packages = Arc::new(Packages::new(super::game::search_paths(&args.path)));
    let package = packages.add(package);
    let path = within(&package.name, &args.object)?;
    let classes = CompiledClasses::new(Arc::clone(&packages));
    let mut editor = PackageEditor::new(Arc::clone(&package));
    let options = TextureOptions {
        transparency: match args.transparency {
            TransparencyArg::Auto => None,
            TransparencyArg::None => Some(Transparency::None),
            TransparencyArg::Alpha => Some(Transparency::Alpha),
            TransparencyArg::Masked => Some(Transparency::Masked),
        },
        lod_set: args.lod_set.clone(),
    };
    let (format, size) = (
        image.format,
        (image.levels[0].width, image.levels[0].height),
    );
    // A chain is made for an uncompressed image with one mipmap.
    let mips = if image.format == usagi_pkg::TextureFormat::Rgba8
        && image.levels.len() == 1
        && !args.no_mipmaps
    {
        size.0.max(size.1).max(1).ilog2() as usize + 1
    } else {
        image.levels.len()
    };
    import(
        &mut editor,
        &classes,
        &path,
        image,
        !args.no_mipmaps,
        options,
    )
    .map_err(|e| match e {
        usagi_io::ImportError::Image(e) => format!("{}{}", file(&args.image), e),
        e => format!("{}{}: {}", file(&args.path), args.object, e),
    })?;
    let target = args.output.as_ref().unwrap_or(&args.path);
    editor
        .save(&packages, target)
        .map_err(|e| format!("{}{}", file(target), e))?;
    writeln!(
        out,
        "Texture'{}.{}' added to {} ({}×{} {}, {} mipmaps)",
        package.name,
        path,
        target.display(),
        size.0,
        size.1,
        format.name().trim_start_matches("TEXF_"),
        mips
    )
    .map_err(|e| e.to_string())
}
