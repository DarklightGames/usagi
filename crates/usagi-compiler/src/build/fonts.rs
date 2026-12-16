//! `#exec NEW TrueTypeFontFactory`: a font drawn from a TrueType font, as
//! `UTrueTypeFontFactory` makes it (`Editor/Src/TTFontImport.cpp`; see
//! `usagi_io::true_type_font`).

use std::path::Path;
use std::sync::Arc;

use usagi_io::{
    FontLibrary, TrueTypeFont, editor_texture_data, font_page_tags, load_file_to_string,
    true_type_font,
};
use usagi_pkg::{ObjectFlags, ObjectRef};
use usagi_runtime::CompiledClasses;

use super::{Builder, OBJECT_FLAGS, RF_PUBLIC};
use crate::exec::{character_files, true_type_options};
use crate::{CompileError, Result, bail};

/// Draws font `name` from the factory's properties in `parameters`, its
/// characters' files found from `folder` and its font in `fonts`. It
/// depends on nothing an earlier `#exec` line makes, so a class's fonts
/// are drawn at once, before its lines run (see `Builder::run_execs`).
pub(super) fn render_font(
    folder: Option<&Path>,
    fonts: Option<&FontLibrary>,
    name: &str,
    parameters: &str,
) -> Result<TrueTypeFont> {
    let mut options = true_type_options(parameters);
    if !options.path.is_empty() && !options.wildcard.is_empty() {
        let Some(folder) = folder else {
            bail!("there's no folder to find `{}` in", options.path);
        };
        let files = character_files(folder, &options.path, &options.wildcard);
        if files.is_empty() {
            bail!(
                "there are no files `{}` in `{}`, from {}",
                options.wildcard,
                options.path,
                folder.display()
            );
        }
        for file in files {
            let bytes = std::fs::read(&file)
                .map_err(|e| CompileError::new(format!("{}: {e}", file.display())))?;
            options.file_text.extend(load_file_to_string(&bytes));
        }
    }
    let Some(fonts) = fonts else {
        bail!("there are no fonts to find \"{}\" in", options.font_name);
    };
    let found = fonts
        .find(&options.font_name, options.style, options.italic)
        .map_err(CompileError::new)?;
    true_type_font(name, &found, &options)
        .map_err(|e| CompileError::new(format!("{}: {e}", found.path.display())))
}

impl<'a> Builder<'a> {
    /// `NEW TrueTypeFontFactory`: font `name` in `package` (this package,
    /// or a group in it), with `flags`, its pages inside it, as `rendered`
    /// drew it (see [`render_font`]).
    pub(super) fn import_font(
        &mut self,
        flags: u32,
        package: &str,
        name: &str,
        rendered: Result<TrueTypeFont>,
    ) -> Result<()> {
        let group = self.exec_group(package)?;
        if name.is_empty() {
            bail!("the font has no name");
        }
        let made = rendered?;
        let outer = self.group_export(&group)?;
        if self.editor.find_export(outer, name).is_some() {
            bail!("there's an object `{name}` in `{package}` already, from an earlier line");
        }
        let font_class = self.object("Engine.Font")?;
        let texture_class = self.object("Engine.Texture")?;
        let classes = CompiledClasses::new(Arc::clone(&self.packages));
        let pages = made
            .pages
            .iter()
            .map(|page| {
                let tags =
                    font_page_tags(&classes, page).map_err(|e| CompileError::new(e.to_string()))?;
                Ok((page, tags))
            })
            .collect::<Result<Vec<_>>>()?;

        // The font, then its pages, as the factory makes them.
        let at = self.editor.exports().len();
        let font = usagi_pkg::Font {
            characters: made.characters.clone(),
            textures: (0..pages.len())
                .map(|i| ObjectRef::Export(at + 1 + i))
                .collect(),
            kerning: made.kerning,
            remap: made.remap.clone(),
            is_remapped: i32::from(made.is_remapped),
        };
        let write_font = self.tagged_writer(Vec::new(), font);
        let object = self.editor.add(
            font_class,
            outer,
            name,
            ObjectFlags(flags | OBJECT_FLAGS),
            write_font,
        );
        debug_assert_eq!(object, ObjectRef::Export(at));
        self.note_made(object);
        for (page, tags) in pages {
            let texture = editor_texture_data(&page.editor_texture()).texture;
            let write_page = self.tagged_writer(tags, texture);
            // `new(Font)UTexture`: no flags of its own, and not public (as
            // the pages of the fonts UCC saved are, `ROFontsTwo.utx`'s).
            let made = self.editor.add(
                texture_class,
                object,
                &page.name,
                ObjectFlags(OBJECT_FLAGS & !RF_PUBLIC),
                write_page,
            );
            self.note_made(made);
        }
        Ok(())
    }
}
