//! `#exec TEXTURE IMPORT`: a texture, and the palette of a `P8` one, made
//! as UnrealEd makes them (`Editor/Src/UnEdSrv.cpp:532`; see
//! `usagi_io::texture_factory` and `usagi_io::editor_texture`).

use std::collections::HashMap;
use std::sync::Arc;

use usagi_io::{EditorOptions, EditorProperties, editor_texture, editor_texture_data};
use usagi_pkg::archive::{NameRef, Saver, Serialize};
use usagi_pkg::{ObjectFlags, ObjectRef, TextureFormat};
use usagi_runtime::CompiledClasses;

use super::{Builder, OBJECT_FLAGS};
use crate::defaults::DefaultTags;
use crate::exec::{TextureOptions, file_extension, resolve};
use crate::{CompileError, Result, bail};

/// `RF_Public` and `RF_Standalone` (`Core/Inc/UnObjBas.h`): a texture's
/// flags (`ImportObject<UTexture>( ..., RF_Public|RF_Standalone, ... )`);
/// a palette has only `RF_Public`.
const RF_PUBLIC: u32 = 0x0000_0004;
const RF_STANDALONE: u32 = 0x0008_0000;

impl<'a> Builder<'a> {
    /// `TEXTURE IMPORT`: texture `name` in `package` (this package, or a
    /// group in it), from `file`.
    pub(super) fn import_texture(
        &mut self,
        package: &str,
        file: &str,
        name: &str,
        options: &TextureOptions,
    ) -> Result<()> {
        let group = self.exec_group(package)?;
        if name.is_empty() {
            bail!("the texture has no name");
        }
        if options.next.is_some() {
            bail!("`NEXT=` isn't supported yet");
        }
        if options.alpha_trick {
            bail!("`ALPHATRICK=` isn't supported yet");
        }
        let Some(folder) = &self.folder else {
            bail!("there's no folder to find `{file}` in");
        };
        let Some(path) = resolve(folder, file) else {
            bail!("there's no file `{file}` in {}", folder.display());
        };
        let bytes = std::fs::read(&path)
            .map_err(|e| CompileError::new(format!("{}: {e}", path.display())))?;
        let extension = file_extension(file);
        let image = usagi_io::texture_factory(extension, &bytes)
            .map_err(|e| CompileError::new(format!("{}: {e}", path.display())))?;
        let paletted = image.format == TextureFormat::P8;
        let bmp = extension.eq_ignore_ascii_case("bmp");
        if paletted && image.palette.iter().any(|c| c.a != 255) {
            // The factory gives such a texture `PF_AlphaTexture` and takes
            // away `PF_Masked`, but in its object flags.
            bail!("an 8-bit BMP with alpha in its palette isn't supported yet");
        }
        let dxt = options.dxt.map(|dxt| match dxt {
            1 => TextureFormat::Dxt1,
            3 => TextureFormat::Dxt3,
            _ => TextureFormat::Dxt5,
        });
        let made = editor_texture(
            image,
            &EditorOptions {
                mips: options.mips,
                masked: options.masked,
                alpha: options.alpha,
                modulated: options.modulated,
                additive: options.additive,
                dxt,
            },
        )
        .map_err(|e| CompileError::new(format!("{}: {e}", path.display())))?;

        let outer = self.group_export(&group)?;
        if self.editor.find_export(outer, name).is_some() {
            bail!("there's an object `{name}` in `{package}` already, from an earlier line");
        }
        // The factory links frames of an animation (`Name_A00`, `Name_A01`)
        // through `AnimNext`.
        if let Some(frame) = animation_frame(name) {
            let stem = &name[..name.len() - 2];
            let neighbours = [frame.checked_sub(1), (frame < 99).then_some(frame + 1)];
            if neighbours.into_iter().flatten().any(|n| {
                self.editor
                    .find_export(outer, &format!("{stem}{n:02}"))
                    .is_some()
            }) {
                bail!("linking animation frames (`{name}`) isn't supported yet");
            }
        }

        let texture_class = self.object("Engine.Texture")?;
        // A P8 texture's palette: the texture's `PostLoad` makes a grey one
        // that nothing keeps, and the factory makes the one it uses, a PCX's
        // after and a BMP's before; the factory's is replaced by one made
        // before in the same place with the same colours.
        let palette = if paletted {
            let first = self.palette_name(outer);
            let second = self.palette_name(outer);
            let existing = self
                .made_palettes
                .iter()
                .find(|(at, colors, _)| *at == outer && *colors == made.palette)
                .map(|(_, _, palette)| *palette);
            let class = self.object("Engine.Palette")?;
            Some((if bmp { first } else { second }, existing, class))
        } else {
            None
        };
        let next = self.editor.exports().len();
        let (texture_at, palette_ref) = match &palette {
            Some((_, Some(existing), _)) => (next, *existing),
            Some((_, None, _)) if bmp => (next + 1, ObjectRef::Export(next)),
            Some((_, None, _)) => (next, ObjectRef::Export(next + 1)),
            None => (next, ObjectRef::Null),
        };
        let classes = CompiledClasses::new(Arc::clone(&self.packages));
        let tags = usagi_io::editor_texture_tags(
            &classes,
            &made,
            &EditorProperties {
                lod_set: options.lod_set,
                normal_lod: options.normal_lod,
                u_clamp: options.u_clamp,
                v_clamp: options.v_clamp,
            },
            palette_ref,
        )
        .map_err(|e| CompileError::new(e.to_string()))?;
        let none = NameRef(self.editor.name("None") as i32);
        let write_texture = self.tagged_writer(tags, editor_texture_data(&made).texture);
        let (version, licensee) = (
            self.editor.summary.version(),
            self.editor.summary.licensee_version(),
        );

        let add_palette = |builder: &mut Self| {
            if let Some((name, None, class)) = &palette {
                let colors = made.palette.clone();
                let hooks = Arc::clone(&builder.hooks);
                let none = none.clone();
                let object = builder.editor.add(
                    *class,
                    outer,
                    name,
                    ObjectFlags(RF_PUBLIC | OBJECT_FLAGS),
                    move |offset| {
                        let hooks = hooks.lock().expect("the hooks").clone();
                        let mut saver = Saver::new(version, licensee).at(offset).hooked(hooks);
                        none.clone().serialize(&mut saver)?;
                        usagi_pkg::Palette {
                            colors: colors.clone(),
                        }
                        .serialize(&mut saver)?;
                        Ok(saver.into_bytes())
                    },
                );
                debug_assert_eq!(object, palette_ref);
                builder
                    .made_palettes
                    .push((outer, made.palette.clone(), object));
                builder.note_made(object);
            }
        };
        if bmp {
            add_palette(self);
        }
        let object = self.editor.add(
            texture_class,
            outer,
            name,
            ObjectFlags(RF_PUBLIC | RF_STANDALONE | OBJECT_FLAGS),
            write_texture,
        );
        debug_assert_eq!(object, ObjectRef::Export(texture_at));
        self.note_made(object);
        if !bmp {
            add_palette(self);
        }
        Ok(())
    }

    /// What an export of these tags, then this native data, is saved as:
    /// the tags' names are added now (as adding a name moves the data), and
    /// both are written through the hooks.
    pub(super) fn tagged_writer<T: Serialize + Clone + Send + Sync + 'static>(
        &mut self,
        tags: Vec<usagi_pkg::Property>,
        native: T,
    ) -> impl Fn(usize) -> usagi_pkg::Result<Vec<u8>> + Send + Sync + 'static {
        let mut names = HashMap::new();
        for name in tags
            .iter()
            .flat_map(|tag| [Some(tag.name.clone()), tag.struct_name.clone()])
            .flatten()
            .chain(["None".to_string()])
        {
            let index = NameRef(self.editor.name(&name) as i32);
            names.insert(name.to_lowercase(), index);
        }
        let tags = Arc::new(DefaultTags { tags, names });
        let (version, licensee) = (
            self.editor.summary.version(),
            self.editor.summary.licensee_version(),
        );
        let hooks = Arc::clone(&self.hooks);
        move |offset| {
            let hooks = hooks.lock().expect("the hooks").clone();
            let mut data = crate::defaults::serialize(&tags, hooks.as_ref())?;
            let mut saver = Saver::new(version, licensee)
                .at(offset + data.len())
                .hooked(hooks);
            native.clone().serialize(&mut saver)?;
            data.extend(saver.into_bytes());
            Ok(data)
        }
    }

    /// The name of the next palette made in `outer`, as
    /// `MakeUniqueObjectName` gives it: `Palette` and the count, past any
    /// name that's taken.
    fn palette_name(&mut self, outer: ObjectRef) -> String {
        loop {
            let name = format!("Palette{}", self.palettes);
            self.palettes += 1;
            if self.editor.find_export(outer, &name).is_none() {
                return name;
            }
        }
    }

    /// Notes an export an `#exec` line made, so that the rest of the
    /// package can find it.
    pub(super) fn note_made(&mut self, object: ObjectRef) {
        self.made.push(self.context.clone());
        self.synced = false;
        let path = self.editor_path(object);
        self.paths.insert(path.to_lowercase(), object);
    }
}

/// The frame of an animation a texture's name says it is: `_A` and two
/// digits at its end, in any case (`UTextureFactory::FactoryCreateBinary`).
fn animation_frame(name: &str) -> Option<u32> {
    let bytes = name.as_bytes();
    let end = bytes.len().checked_sub(4)?;
    let tail = &bytes[end..];
    (tail[0] == b'_'
        && tail[1].eq_ignore_ascii_case(&b'a')
        && tail[2].is_ascii_digit()
        && tail[3].is_ascii_digit())
    .then(|| u32::from(tail[2] - b'0') * 10 + u32::from(tail[3] - b'0'))
}

/// The package builder `usagi-pkg`'s tests use.
#[cfg(test)]
#[path = "../../../usagi-pkg/tests/common/mod.rs"]
mod test_packages;

#[cfg(test)]
#[path = "../../../usagi-io/tests/support/font.rs"]
mod test_fonts;

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use usagi_pkg::archive::NameRef;
    use usagi_pkg::{
        Color, Enum, Field, ObjectRef, Package, PackageEditor, Packages, PropertyKind, SearchPath,
        Value,
    };

    use super::super::Source;
    use super::animation_frame;

    use super::test_packages::builder::{Builder, ob};

    fn source(text: &str) -> Source {
        let program = usagi_core::parse_program_with_precedences(
            text,
            &Default::default(),
            &usagi_core::Precedences::stock(),
        )
        .unwrap()
        .program;
        Source {
            path: std::path::PathBuf::new(),
            text: text.to_string(),
            program,
        }
    }

    /// An enum export `name` with these values, in `b`.
    fn enumeration(b: &mut Builder, name: &str, values: &[&str]) -> i32 {
        let enum_class = b.core_class("Enum");
        let export = b.export(enum_class, 0, name);
        let names: Vec<_> = values.iter().map(|v| NameRef(b.name(v))).collect();
        let set = Enum {
            field: Field {
                super_field: ObjectRef::Null,
                next: ObjectRef::Null,
            },
            names,
        };
        let data = [vec![0], b.saved(set)].concat();
        b.set_data(export, data);
        export
    }

    /// `Engine`, with `Texture` (with only `USize` unless `whole`), its
    /// enums, a `Color` and `Palette`; and an empty `Core` to take the file
    /// format from.
    fn game_with(whole: bool) -> (tempfile::TempDir, Arc<Packages>) {
        let dir = tempfile::tempdir().unwrap();
        let mut b = Builder::new();
        let struct_class = b.core_class("Struct");
        let color = b.export(struct_class, 0, "Color");
        let byte = || PropertyKind::Byte {
            enumeration: ObjectRef::Null,
        };
        let mut next = 0;
        for name in ["A", "R", "G", "B"] {
            next = b.property(color, name, byte(), 1, 0, next);
        }
        let mut color_struct = b.structure("Color", 0, next);
        color_struct.field.next = ObjectRef::Null;
        let data = [vec![0], b.saved(color_struct)].concat();
        b.set_data(color, data);
        let lod = enumeration(
            &mut b,
            "ELODSet",
            &["LODSET_None", "LODSET_World", "LODSET_PlayerSkin"],
        );
        let format = enumeration(
            &mut b,
            "ETextureFormat",
            &[
                "TEXF_P8",
                "TEXF_RGBA7",
                "TEXF_RGB16",
                "TEXF_DXT1",
                "TEXF_RGB8",
                "TEXF_RGBA8",
                "TEXF_NODATA",
                "TEXF_DXT3",
                "TEXF_DXT5",
                "TEXF_L8",
                "TEXF_G16",
            ],
        );
        let clamp = enumeration(&mut b, "ETexClampMode", &["TC_Wrap", "TC_Clamp"]);
        let texture = b.export(0, 0, "Texture");
        let byte_of = |e: i32| PropertyKind::Byte { enumeration: ob(e) };
        let color_kind = || PropertyKind::Struct {
            structure: ob(color),
        };
        let properties = if whole {
            vec![
                (
                    "Palette",
                    PropertyKind::Object {
                        class: ObjectRef::Null,
                    },
                ),
                ("Format", byte_of(format)),
                ("LODSet", byte_of(lod)),
                ("UBits", byte()),
                ("VBits", byte()),
                ("USize", PropertyKind::Int),
                ("VSize", PropertyKind::Int),
                ("UClamp", PropertyKind::Int),
                ("VClamp", PropertyKind::Int),
                ("MipZero", color_kind()),
                ("MaxColor", color_kind()),
                ("bAlphaTexture", PropertyKind::Bool),
                ("bMasked", PropertyKind::Bool),
                ("NormalLOD", PropertyKind::Int),
                ("UClampMode", byte_of(clamp)),
                ("VClampMode", byte_of(clamp)),
            ]
        } else {
            vec![("USize", PropertyKind::Int)]
        };
        let mut next = 0;
        // In reverse: the last one made is the first of the chain.
        for (name, kind) in properties.into_iter().rev() {
            next = b.property(texture, name, kind, 1, 0, next);
        }
        // Defaults: `LODSet=1`.
        let defaults = if whole {
            b.simple("LODSet", 1, &[1])
        } else {
            Vec::new()
        };
        b.set_class(texture, 0, next, defaults);
        let palette = b.export(0, 0, "Palette");
        b.set_class(palette, 0, 0, Vec::new());
        let font = b.export(0, 0, "Font");
        b.set_class(font, 0, 0, Vec::new());
        b.write(dir.path(), "Engine.u");
        let packages = Packages::new(vec![SearchPath::from_pattern(dir.path(), "*.u")]);
        let mut core = PackageEditor::create("Core", 0x9E2A_83C1, 128, 29).unwrap();
        packages.add(core.snapshot(&packages).unwrap());
        (dir, Arc::new(packages))
    }

    fn game() -> (tempfile::TempDir, Arc<Packages>) {
        game_with(true)
    }

    /// An 8-bit PCX, `width`×1, of `pixels`, colour `i` being (`i`, `i` +
    /// `shift`, `i`).
    fn pcx(pixels: &[u8], shift: u8) -> Vec<u8> {
        let mut file = vec![0; 128];
        file[0] = 10;
        file[3] = 8;
        file[8..10].copy_from_slice(&(pixels.len() as u16 - 1).to_le_bytes());
        file[65] = 1;
        file[66..68].copy_from_slice(&(pixels.len() as u16).to_le_bytes());
        file.extend(pixels);
        file.extend((0..=255u8).flat_map(|i| [i, i.wrapping_add(shift), i]));
        file
    }

    /// An 8-bit BMP 1×1 of colour 1, whose palette has `alpha`.
    fn bmp(alpha: u8) -> Vec<u8> {
        let mut file = b"BM".to_vec();
        file.extend([0; 8]);
        file.extend(62u32.to_le_bytes());
        file.extend(40u32.to_le_bytes());
        file.extend(1i32.to_le_bytes());
        file.extend(1i32.to_le_bytes());
        file.extend(1u16.to_le_bytes());
        file.extend(8u16.to_le_bytes());
        file.extend([0; 16]);
        file.extend(2u32.to_le_bytes());
        file.extend(0u32.to_le_bytes());
        file.extend([1, 2, 3, alpha, 4, 5, 6, alpha]);
        file.extend([1, 0, 0, 0]);
        file
    }

    /// A 32-bit TGA, 4×4, all one colour.
    fn tga() -> Vec<u8> {
        let mut file = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 4, 0, 32, 0];
        file.extend([10, 20, 30, 255].repeat(16));
        file
    }

    /// A folder `Mod`, with `Textures/` holding these.
    fn folder() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Mod");
        let textures = folder.join("Textures");
        std::fs::create_dir_all(&textures).unwrap();
        for (name, bytes) in [
            ("A.pcx", pcx(&[1, 2], 0)),
            ("B.pcx", pcx(&[1, 2], 1)),
            ("Odd.pcx", pcx(&[1, 2, 3], 0)),
            ("C.bmp", bmp(0)),
            ("Alpha.bmp", bmp(7)),
            ("D.tga", tga()),
            ("E.dds", vec![0; 4]),
        ] {
            std::fs::write(textures.join(name), bytes).unwrap();
        }
        (dir, folder)
    }

    /// Runs the `#exec` lines of `text` in package `Mod`, with palettes
    /// counted from `first`, and reads what it made.
    fn run(packages: &Arc<Packages>, first: u32, lines: &str) -> Result<Package, String> {
        let (_dir, folder) = folder();
        run_in(packages, first, lines, Some(&folder))
    }

    fn run_in(
        packages: &Arc<Packages>,
        first: u32,
        lines: &str,
        folder: Option<&Path>,
    ) -> Result<Package, String> {
        run_with(packages, first, lines, folder, None)
    }

    fn run_with(
        packages: &Arc<Packages>,
        first: u32,
        lines: &str,
        folder: Option<&Path>,
        fonts: Option<Arc<usagi_io::FontLibrary>>,
    ) -> Result<Package, String> {
        let mut builder = super::super::Builder::new(
            Arc::clone(packages),
            "Mod",
            vec!["Core".into(), "Engine".into()],
        )
        .unwrap()
        .with_palettes(first);
        if let Some(fonts) = fonts {
            builder = builder.with_fonts(fonts);
        }
        if let Some(folder) = folder {
            builder = builder.with_folder(folder.to_path_buf());
        }
        let text = format!("class A extends Object;\n{lines}\n");
        let source = Box::leak(Box::new(source(&text)));
        builder.run_execs(source).map_err(|e| e.message)?;
        let bytes = builder.editor.to_bytes(packages).unwrap();
        let mut package = Package::from_bytes(&bytes).unwrap();
        package.name = "Mod".into();
        Ok(package)
    }

    /// The exports' classes and paths, in order.
    fn exports(package: &Package) -> Vec<String> {
        (0..package.exports().len())
            .map(|i| {
                let class = package.full_path(package.exports()[i].class).unwrap();
                let path = package.path(ObjectRef::Export(i)).unwrap();
                format!("{class} {path}")
            })
            .collect()
    }

    fn export(package: &Package, path: &str) -> usize {
        (0..package.exports().len())
            .find(|&i| package.path(ObjectRef::Export(i)).as_deref() == Some(path))
            .unwrap_or_else(|| panic!("no {path}"))
    }

    /// A texture's tags and native data.
    fn texture(
        packages: &Packages,
        package: &Package,
        path: &str,
    ) -> (Vec<(String, Value)>, usagi_pkg::Texture) {
        let package = Arc::new(package.clone());
        let at = export(&package, path);
        let mut properties = packages.properties(&package, at).unwrap();
        let tags = properties
            .by_ref()
            .map(|p| {
                let p = p.unwrap();
                (p.name, p.value)
            })
            .collect();
        let (texture, end) = package.read_native(at, properties.offset()).unwrap();
        assert_eq!(end, package.export_data(at).len());
        (tags, texture)
    }

    fn tag<'a>(tags: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
        tags.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }

    fn palette(package: &Package, path: &str) -> Vec<Color> {
        let at = export(package, path);
        package
            .read_native::<usagi_pkg::Palette>(at, 1)
            .unwrap()
            .0
            .colors
    }

    #[test]
    fn a_pcx_texture_is_made_with_its_palette_after_it() {
        let (_game, packages) = game();
        let package = run(
            &packages,
            0,
            "#exec TEXTURE IMPORT FILE=Textures\\A.pcx NAME=A MIPS=Off MASKED=1\n\
             #exec TEXTURE IMPORT FILE=textures\\a.PCX NAME=Again GROUP=Skins\n\
             #exec TEXTURE IMPORT FILE=Textures\\A.pcx NAME=Same",
        )
        .unwrap();
        // The grey palette each texture makes isn't kept, but has its name:
        // Palette0 and Palette2. A palette like one made before in the same
        // place is that one.
        assert_eq!(
            exports(&package),
            [
                "Engine.Texture A",
                "Engine.Palette Palette1",
                "Core.Package Skins",
                "Engine.Texture Skins.Again",
                "Engine.Palette Skins.Palette3",
                "Engine.Texture Same",
            ]
        );
        let a = export(&package, "A");
        assert_eq!(package.exports()[a].flags.0, 0x000F_0004);
        let palette_at = export(&package, "Palette1");
        assert_eq!(package.exports()[palette_at].flags.0, 0x0007_0004);
        let colors = palette(&package, "Palette1");
        assert_eq!(colors.len(), 256);
        assert_eq!(
            colors[2],
            Color {
                r: 2,
                g: 2,
                b: 2,
                a: 255
            }
        );

        let (tags, native) = texture(&packages, &package, "A");
        assert_eq!(
            tag(&tags, "Palette"),
            Some(&Value::Object(ObjectRef::Export(palette_at)))
        );
        assert_eq!(tag(&tags, "bMasked"), Some(&Value::Bool(true)));
        assert_eq!(tag(&tags, "Format"), None);
        assert_eq!(native.mips.len(), 1);
        assert_eq!(native.mips[0].data.items, [1, 2]);
        let (tags, native) = texture(&packages, &package, "Same");
        assert_eq!(
            tag(&tags, "Palette"),
            Some(&Value::Object(ObjectRef::Export(palette_at)))
        );
        assert_eq!(native.mips.len(), 2);
        let (tags, _) = texture(&packages, &package, "Skins.Again");
        assert_eq!(
            tag(&tags, "Palette"),
            Some(&Value::Object(ObjectRef::Export(export(
                &package,
                "Skins.Palette3"
            ))))
        );
    }

    #[test]
    fn palettes_are_counted_on_and_past_names_taken() {
        let (_game, packages) = game();
        // A BMP's palette comes before its texture, and takes the first
        // number. A name that's taken is passed over.
        let package = run(
            &packages,
            4,
            "#exec TEXTURE IMPORT FILE=Textures\\D.tga NAME=Palette7\n\
             #exec TEXTURE IMPORT FILE=Textures\\C.bmp\n\
             #exec TEXTURE IMPORT FILE=Textures\\B.pcx",
        )
        .unwrap();
        assert_eq!(
            exports(&package),
            [
                "Engine.Texture Palette7",
                "Engine.Palette Palette4",
                "Engine.Texture C",
                "Engine.Texture B",
                "Engine.Palette Palette8",
            ]
        );
        assert_eq!(
            palette(&package, "Palette4")[0],
            Color {
                r: 3,
                g: 2,
                b: 1,
                a: 255
            }
        );
        let (tags, _) = texture(&packages, &package, "C");
        assert_eq!(
            tag(&tags, "Palette"),
            Some(&Value::Object(ObjectRef::Export(1)))
        );
    }

    #[test]
    fn options_set_properties_and_compress() {
        let (_game, packages) = game();
        let package = run(
            &packages,
            0,
            "#exec TEXTURE IMPORT FILE=Textures\\D.tga NAME=D DXT=3 UCLAMPMODE=CLAMP \
             VCLAMPMODE=WRAP LODSET=2 NORMALLOD=1 ALPHA=1",
        )
        .unwrap();
        let (tags, native) = texture(&packages, &package, "D");
        assert_eq!(tag(&tags, "Format"), Some(&Value::Byte(7)));
        assert_eq!(tag(&tags, "UClampMode"), Some(&Value::Byte(1)));
        assert_eq!(tag(&tags, "VClampMode"), None);
        assert_eq!(tag(&tags, "LODSet"), Some(&Value::Byte(2)));
        assert_eq!(tag(&tags, "NormalLOD"), Some(&Value::Int(1)));
        assert_eq!(tag(&tags, "bAlphaTexture"), Some(&Value::Bool(true)));
        assert_eq!(tag(&tags, "Palette"), None);
        assert_eq!(native.mips.len(), 3);
        for (dxt, format) in [(1, 3), (5, 8)] {
            let package = run(
                &packages,
                0,
                &format!("#exec TEXTURE IMPORT FILE=Textures\\D.tga DXT={dxt}"),
            )
            .unwrap();
            let (tags, _) = texture(&packages, &package, "D");
            assert_eq!(tag(&tags, "Format"), Some(&Value::Byte(format)), "{dxt}");
        }
    }

    #[test]
    fn what_can_go_wrong() {
        let (_game, packages) = game();
        for (lines, error) in [
            (
                "#exec TEXTURE IMPORT FILE=Textures\\A.pcx PACKAGE=Other",
                "it makes an object in package `Other`",
            ),
            (
                "#exec TEXTURE IMPORT FILE=Textures\\.pcx",
                "the texture has no name",
            ),
            (
                "#exec TEXTURE IMPORT FILE=Textures\\A.pcx NEXT=B",
                "`NEXT=` isn't supported yet",
            ),
            (
                "#exec TEXTURE IMPORT FILE=Textures\\A.pcx ALPHATRICK=1",
                "`ALPHATRICK=` isn't supported yet",
            ),
            (
                "#exec TEXTURE IMPORT FILE=Textures\\Z.pcx",
                "there's no file `Textures\\Z.pcx` in",
            ),
            (
                "#exec TEXTURE IMPORT FILE=Textures\\E.dds",
                "Bad image format for texture import",
            ),
            (
                "#exec TEXTURE IMPORT FILE=Textures\\Odd.pcx",
                "texture dimensions are not powers of two",
            ),
            (
                "#exec TEXTURE IMPORT FILE=Textures\\Alpha.bmp",
                "an 8-bit BMP with alpha in its palette isn't supported yet",
            ),
            (
                "#exec TEXTURE IMPORT FILE=Textures\\A.pcx MODULATED=1",
                "not P8",
            ),
            (
                "#exec TEXTURE IMPORT FILE=Textures\\A.pcx\n#exec TEXTURE IMPORT FILE=Textures\\B.pcx NAME=A",
                "there's an object `A` in `Mod` already",
            ),
            (
                "#exec TEXTURE IMPORT FILE=Textures\\A.pcx NAME=Fire_A01\n\
                 #exec TEXTURE IMPORT FILE=Textures\\A.pcx NAME=Fire_a02",
                "linking animation frames (`Fire_a02`) isn't supported yet",
            ),
            (
                "#exec TEXTURE IMPORT FILE=Textures\\A.pcx NAME=Fire_A01\n\
                 #exec TEXTURE IMPORT FILE=Textures\\A.pcx NAME=Fire_A00",
                "linking animation frames (`Fire_A00`)",
            ),
        ] {
            let got = run(&packages, 0, lines).unwrap_err();
            assert!(got.contains(error), "{lines}: {got}");
            assert!(got.starts_with("`#exec TEXTURE IMPORT"), "{got}");
        }
        // Frames that aren't next to each other aren't linked.
        run(
            &packages,
            0,
            "#exec TEXTURE IMPORT FILE=Textures\\A.pcx NAME=Fire_A00\n\
             #exec TEXTURE IMPORT FILE=Textures\\A.pcx NAME=Fire_A99\n\
             #exec TEXTURE IMPORT FILE=Textures\\A.pcx NAME=Fire_A02",
        )
        .unwrap();
        // No folder; a `Texture` class that isn't the engine's.
        let got = run_in(&packages, 0, "#exec TEXTURE IMPORT FILE=a.pcx", None).unwrap_err();
        assert!(
            got.contains("there's no folder to find `a.pcx` in"),
            "{got}"
        );
        let (_broken_dir, broken) = game_with(false);
        let got = run(&broken, 0, "#exec TEXTURE IMPORT FILE=Textures\\D.tga").unwrap_err();
        assert!(got.contains("Engine.Texture has no property"), "{got}");
    }

    #[test]
    fn animation_frames_are_names_ending_in_a_and_two_digits() {
        assert_eq!(animation_frame("Fire_A07"), Some(7));
        assert_eq!(animation_frame("x_a42"), Some(42));
        for name in ["A07", "Fire_B07", "Fire-A07", "Fire_A7x", "Fire_Ax7"] {
            assert_eq!(animation_frame(name), None, "{name}");
        }
    }

    /// Fonts of the test font, `Test`, in a folder.
    fn fonts() -> (tempfile::TempDir, Arc<usagi_io::FontLibrary>) {
        let dir = tempfile::tempdir().unwrap();
        super::test_fonts::write(dir.path(), "Test.ttf", &Default::default());
        let library = usagi_io::FontLibrary::new(&[dir.path().to_path_buf()], &[]);
        (dir, Arc::new(library))
    }

    #[test]
    fn a_true_type_font_is_made_with_its_pages_inside_it() {
        let (_game, packages) = game();
        let (_fonts, library) = fonts();
        let package = run_with(
            &packages,
            0,
            "#exec new TrueTypeFontFactory Name=F FontName=\"Test\" Height=12 Chars=\"Aa\" USize=16 VSize=16 AntiAlias=1",
            None,
            Some(library),
        )
        .unwrap();
        let names = exports(&package);
        assert_eq!(names[0], "Engine.Font F");
        assert!(names.len() > 1);
        for (i, name) in names.iter().enumerate().skip(1) {
            assert!(name.starts_with("Engine.Texture F.F_Page"), "{name}");
            assert_eq!(package.exports()[i].flags.0, 0x0007_0000, "{name}");
        }
        assert_eq!(package.exports()[0].flags.0, 0x000F_0004);
        let (font, end) = package.read_native::<usagi_pkg::Font>(0, 1).unwrap();
        assert_eq!(end, package.export_data(0).len());
        assert_eq!(font.textures.len(), names.len() - 1);
        assert_eq!(font.textures[0], ObjectRef::Export(1));
        assert!(font.characters[usize::from(b'A')].u_size > 0);
        let (tags, native) = texture(&packages, &package, "F.F_PageA");
        // `LODSET_None`, though the class's default is `LODSET_World`.
        assert_eq!(tag(&tags, "LODSet"), Some(&Value::Byte(0)));
        assert_eq!(tag(&tags, "bAlphaTexture"), Some(&Value::Bool(true)));
        // Taller than `VSize`: a cell of 12 points is 16 pixels, and more.
        assert_eq!(native.mips[0].data.items.len(), 16 * 32 * 4);
    }

    #[test]
    fn a_true_type_font_draws_the_characters_of_its_files() {
        let (_game, packages) = game();
        let (_fonts, library) = fonts();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Mod");
        std::fs::create_dir_all(dir.path().join("Chars")).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        // UTF-16 with a byte-order mark: А (0x410) and A.
        std::fs::write(
            dir.path().join("Chars/ru.txt"),
            [0xff, 0xfe, 0x10, 0x04, 0x41, 0x00],
        )
        .unwrap();
        let line = "#exec new TrueTypeFontFactory Name=F FontName=Test Height=12 \
                    Path=..\\Chars Wildcard=*.txt USize=64 VSize=64";
        let package = run_with(
            &packages,
            0,
            line,
            Some(&folder),
            Some(Arc::clone(&library)),
        )
        .unwrap();
        let (font, _) = package.read_native::<usagi_pkg::Font>(0, 1).unwrap();
        assert_eq!(font.is_remapped, 1);
        let extra: Vec<_> = font
            .remap
            .iter()
            .filter(|r| r.character >= 256)
            .map(|r| r.character)
            .collect();
        assert_eq!(extra, [0x410]);
        // Files it doesn't find fail it.
        let line = line.replace("*.txt", "*.int");
        let got = run_with(&packages, 0, &line, Some(&folder), Some(library)).unwrap_err();
        assert!(
            got.contains("there are no files `*.int` in `..\\Chars`"),
            "{got}"
        );
    }

    #[test]
    fn fonts_that_cant_be_made() {
        let (_game, packages) = game();
        let (_fonts, library) = fonts();
        for (line, fonts, error) in [
            (
                "Name=F",
                None,
                "there are no fonts to find \"MS Sans Serif\" in",
            ),
            (
                "Name=F FontName=Nope",
                Some(&library),
                "there's no font \"Nope\"",
            ),
            ("FontName=Test", Some(&library), "the font has no name"),
            (
                "Name=F FontName=Test Underline=1",
                Some(&library),
                "Test.ttf:",
            ),
            (
                "Name=F FontName=Test Chars=A\n#exec new TrueTypeFontFactory Name=F FontName=Test Chars=A",
                Some(&library),
                "there's an object `F` in `Mod` already",
            ),
        ] {
            let lines = format!("#exec new TrueTypeFontFactory {line}");
            let got = run_with(&packages, 0, &lines, None, fonts.cloned()).unwrap_err();
            assert!(got.contains(error), "{line}: {got}");
        }
    }
}
