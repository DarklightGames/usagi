//! Running a class's `#exec` lines (see `crate::exec`): the objects they
//! make in the package.

use std::sync::Arc;

use usagi_pkg::archive::{LazyArray, NameRef, Saver, Serialize};
use usagi_pkg::{ObjectFlags, ObjectRef};

use usagi_io::TrueTypeFont;

use super::fonts::render_font;
use super::{Builder, OBJECT_FLAGS, Source};
use crate::exec::{
    Command, ExecLine, command, exec_lines, file_extension, is_this_package, resolve,
};
use crate::{Result, bail};

/// The licensee version from which a sound's native data has a
/// `Likelihood` (see `usagi_pkg::Sound`).
const SOUND_LIKELIHOOD_LICENSEE_VERSION: u16 = 2;

impl<'a> Builder<'a> {
    /// Runs the `#exec` lines of `source`'s class, in order. An `OBJ LOAD`
    /// into another package, and the lines UCC runs nothing for, make
    /// nothing here (`Make` deals with them).
    ///
    /// Its fonts (`NEW TrueTypeFontFactory`) are drawn first, all at once:
    /// drawing one depends on nothing an earlier line makes. The objects
    /// are still made line by line, and a font's error is the error of its
    /// line, met in order.
    pub(super) fn run_execs(&mut self, source: &'a Source) -> Result<()> {
        let lines = exec_lines(&source.text);
        let mut fonts = self.render_fonts(&lines);
        for (line, font) in lines.iter().zip(&mut fonts) {
            self.run_exec(line, font.take())
                .map_err(|e| e.at(&source.path, line.line))?;
        }
        Ok(())
    }

    /// The font each of `lines` that's a `NEW TrueTypeFontFactory` draws
    /// (see [`render_font`]), in parallel; `None` for the others.
    fn render_fonts(&self, lines: &[ExecLine]) -> Vec<Option<Result<TrueTypeFont>>> {
        use rayon::prelude::*;
        let (folder, fonts) = (self.folder.as_deref(), self.fonts.as_deref());
        let package = self.name.as_str();
        lines
            .par_iter()
            .map(|line| match command(&line.command, package) {
                Command::New {
                    class,
                    name,
                    parameters,
                    ..
                } if class.eq_ignore_ascii_case("TrueTypeFontFactory") => {
                    Some(render_font(folder, fonts, &name, &parameters))
                }
                _ => None,
            })
            .collect()
    }

    /// Runs one `#exec` line, with the font it draws if it's a
    /// `NEW TrueTypeFontFactory` (see [`Builder::render_fonts`]).
    fn run_exec(&mut self, line: &ExecLine, font: Option<Result<TrueTypeFont>>) -> Result<()> {
        // What failed, after the line that ran it.
        let quoted = |e: crate::CompileError| crate::CompileError {
            message: format!("`{}`: {}", line.text, e.message),
            ..e
        };
        match command(&line.command, &self.name) {
            Command::Load {
                file,
                package: Some(package),
            } if is_this_package(&package, &self.name) => {
                self.merge_file(&package, &file).map_err(quoted)?;
            }
            Command::Load { .. } | Command::Nothing(_) => {}
            Command::New {
                class,
                flags,
                package,
                file,
                name,
                ..
            } if class.eq_ignore_ascii_case("Sound") => {
                self.import_sound(&line.text, flags, &package, &file, &name)
                    .map_err(quoted)?;
            }
            Command::TextureImport {
                package,
                file,
                name,
                options,
            } => {
                self.import_texture(&package, &file, &name, &options)
                    .map_err(quoted)?;
            }
            Command::New {
                class,
                flags,
                package,
                name,
                parameters,
                ..
            } if class.eq_ignore_ascii_case("TrueTypeFontFactory") => {
                let font = font.unwrap_or_else(|| {
                    render_font(
                        self.folder.as_deref(),
                        self.fonts.as_deref(),
                        &name,
                        &parameters,
                    )
                });
                self.import_font(flags, &package, &name, font)
                    .map_err(quoted)?;
            }
            Command::New { class, .. } => {
                bail!("`{}` isn't supported yet (`NEW {class}`)", line.text)
            }
            Command::Other(words) => bail!("`{}` isn't supported yet (`{words}`)", line.text),
        }
        Ok(())
    }

    /// `NEW SOUND`: a `Sound` whose data is the file's bytes and whose type
    /// is its extension, as `USoundFactory::FactoryCreateBinary` makes one
    /// from a `.wav` or `.mp3` (`Editor/Src/UnEdFact.cpp:1754`), at
    /// `package.name` (`package` is this package, or a group in it).
    fn import_sound(
        &mut self,
        text: &str,
        flags: u32,
        package: &str,
        file: &str,
        name: &str,
    ) -> Result<()> {
        let group = self.exec_group(package)?;
        if name.is_empty() {
            bail!("the sound has no name");
        }
        let extension = file_extension(file);
        if !["wav", "mp3"]
            .iter()
            .any(|e| extension.eq_ignore_ascii_case(e))
        {
            bail!("Unrecognized sound format '{extension}'");
        }
        let Some(folder) = &self.folder else {
            bail!("there's no folder to find `{file}` in");
        };
        let Some(path) = resolve(folder, file) else {
            bail!("there's no file `{file}` in {}", folder.display());
        };
        let bytes = std::fs::read(&path)
            .map_err(|e| crate::CompileError::new(format!("{}: {e}", path.display())))?;
        let class = self.object("Engine.Sound")?;
        let outer = self.group_export(&group)?;
        if self.editor.find_export(outer, name).is_some() {
            bail!(
                "there's an object `{name}` in `{package}` already, from an earlier line ({text})"
            );
        }
        // The engine keeps a name as it first saw it, which is how the
        // packages loaded so far spell it.
        let file_type = self.spelled(extension);
        let file_type = NameRef(self.editor.name(&file_type) as i32);
        let none = NameRef(self.editor.name("None") as i32);
        let (version, licensee) = (
            self.editor.summary.version(),
            self.editor.summary.licensee_version(),
        );
        // A new sound's `Likelihood`: 1, as UCC wrote it for Darkest Hour's
        // sounds (Red Orchestra's `USound` isn't in the engine's source).
        let likelihood = (licensee >= SOUND_LIKELIHOOD_LICENSEE_VERSION).then_some(1.0);
        let bytes = Arc::new(bytes);
        let hooks = Arc::clone(&self.hooks);
        let object = self.editor.add(
            class,
            outer,
            name,
            ObjectFlags(flags | OBJECT_FLAGS),
            move |offset| {
                let hooks = hooks.lock().expect("the hooks").clone();
                let mut head = Saver::new(version, licensee).hooked(hooks.clone());
                none.clone().serialize(&mut head)?;
                let head = head.into_bytes();
                let mut saver = Saver::new(version, licensee)
                    .at(offset + head.len())
                    .hooked(hooks);
                usagi_pkg::Sound {
                    file_type: file_type.clone(),
                    likelihood,
                    data: LazyArray {
                        seek_pos: None,
                        items: bytes.to_vec(),
                    },
                }
                .serialize(&mut saver)?;
                let mut data = head;
                data.extend(saver.into_bytes());
                Ok(data)
            },
        );
        self.made.push(self.context.clone());
        self.synced = false;
        let path = self.editor_path(object);
        self.paths.insert(path.to_lowercase(), object);
        Ok(())
    }

    /// `OBJ LOAD FILE=file PACKAGE=package`, `package` being this one: every
    /// object of the file becomes one of this package, as `LoadPackage`
    /// loads a file into a package of another name
    /// (`Editor/Src/UnEdSrv.cpp:501`). The file is found as
    /// `appFindPackageFile` finds it (`Core/Src/UnMisc.cpp:1868`): as named,
    /// from the package's folder, and else by its name in the packages'
    /// folders. Loading a file again does nothing: UCC's loader, reset
    /// after the first load (`ResetLoaders`), loads the same objects back
    /// in place (`Core/Src/UnObj.cpp:3530`).
    fn merge_file(&mut self, package: &str, file: &str) -> Result<()> {
        if package.contains('.') {
            bail!("loading a file into a group isn't supported yet");
        }
        let Some(name) = crate::make::loaded_package(file, None) else {
            bail!("there's no file to load");
        };
        let found = self
            .folder
            .as_deref()
            .and_then(|folder| resolve(folder, file));
        let key = match &found {
            Some(path) => path.to_string_lossy().to_lowercase(),
            None => name.to_lowercase(),
        };
        if self.merged.contains(&key) {
            return Ok(());
        }
        let source = match found {
            Some(path) => {
                let mut source = usagi_pkg::Package::open(&path)
                    .map_err(|e| crate::CompileError::new(format!("{}: {e}", path.display())))?;
                source.name = name;
                Arc::new(source)
            }
            None => match self.packages.get(&name) {
                Some(source) => source,
                None => bail!("there's no package `{name}` to load"),
            },
        };
        let before = self.editor.exports().len();
        let hooks = Arc::clone(&self.hooks);
        self.editor
            .merge(source, &self.packages, move || {
                hooks.lock().expect("the hooks").clone()
            })
            .map_err(|e| crate::CompileError::new(e.to_string()))?;
        for i in before..self.editor.exports().len() {
            self.made.push(self.context.clone());
            let path = self.editor_path(ObjectRef::Export(i));
            self.paths.insert(path.to_lowercase(), ObjectRef::Export(i));
        }
        self.synced = false;
        self.merged.insert(key);
        Ok(())
    }

    /// The groups of this package that `package` (`Pkg` or `Pkg.Group`, in
    /// any case) is: the part after the package's name. An object `NEW`
    /// makes in another package isn't saved with this one.
    pub(super) fn exec_group(&self, package: &str) -> Result<String> {
        let (first, group) = package.split_once('.').unwrap_or((package, ""));
        if !first.eq_ignore_ascii_case(&self.name) {
            bail!(
                "it makes an object in package `{first}`, which isn't saved with `{}`",
                self.name
            );
        }
        Ok(group.to_string())
    }

    /// The export of group `group` (`A.B`), made if it isn't there, each
    /// group made in the order of its parts; `ObjectRef::Null` for none.
    pub(super) fn group_export(&mut self, group: &str) -> Result<ObjectRef> {
        let before = self.editor.exports().len();
        let outer = self
            .editor
            .group(group)
            .map_err(|e| crate::CompileError::new(e.to_string()))?;
        for i in before..self.editor.exports().len() {
            self.made.push(self.context.clone());
            let path = self.editor_path(ObjectRef::Export(i));
            self.paths.insert(path.to_lowercase(), ObjectRef::Export(i));
        }
        if self.editor.exports().len() > before {
            self.synced = false;
        }
        Ok(outer)
    }

    /// `name` as the first package loaded that has it spells it, or as it
    /// is if none has.
    fn spelled(&self, name: &str) -> String {
        for package in self.packages.load_order() {
            let Some(package) = self.packages.get(&package) else {
                continue;
            };
            if let Some(entry) = package
                .names()
                .iter()
                .find(|n| n.name.eq_ignore_ascii_case(name))
            {
                return entry.name.to_string();
            }
        }
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use usagi_pkg::{ObjectFlags, ObjectRef, Package, PackageEditor, Packages};

    use super::super::{Builder, Source};

    /// `Core`, `Engine` with its `Sound` class, and a package of sounds
    /// that spells `WAV` in capitals, in a game of licensee version
    /// `licensee`.
    fn game(licensee: u16) -> Arc<Packages> {
        let packages = Packages::new(Vec::new());
        let new = |name: &str| PackageEditor::create(name, 0x9E2A_83C1, 128, licensee).unwrap();
        let mut core = new("Core");
        let core = core.snapshot(&packages).unwrap();
        packages.add(core);
        let mut engine = new("Engine");
        engine.add_empty(
            ObjectRef::Null,
            ObjectRef::Null,
            "Sound",
            ObjectFlags(0x000F_0004),
        );
        let engine = engine.snapshot(&packages).unwrap();
        packages.add(engine);
        let mut sounds = new("Sounds");
        sounds.name("WAV");
        let sounds = sounds.snapshot(&packages).unwrap();
        packages.add(sounds);
        Arc::new(packages)
    }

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

    /// A folder `Mod`, with `Sounds/Cow/walk.wav`.
    fn folder() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Mod");
        let sounds = folder.join("Sounds").join("Cow");
        std::fs::create_dir_all(&sounds).unwrap();
        std::fs::write(sounds.join("walk.wav"), b"RIFF....WAVE").unwrap();
        (dir, folder)
    }

    /// Runs the `#exec` lines of `text` in package `Mod`, and reads what
    /// it made.
    fn run(licensee: u16, text: &str) -> Result<Package, String> {
        let packages = game(licensee);
        let (_dir, folder) = folder();
        let mut builder = Builder::new(
            Arc::clone(&packages),
            "Mod",
            vec!["Core".into(), "Engine".into()],
        )
        .unwrap()
        .with_folder(folder);
        let source = Box::leak(Box::new(source(text)));
        builder.run_execs(source).map_err(|e| e.message)?;
        let bytes = builder.editor.to_bytes(&packages).unwrap();
        Ok(Package::from_bytes(&bytes).unwrap())
    }

    fn sound(package: &Package, path: &str) -> (u32, usagi_pkg::Sound) {
        let export = (0..package.exports().len())
            .find(|&i| {
                package
                    .path(ObjectRef::Export(i))
                    .is_some_and(|p| p.eq_ignore_ascii_case(path))
            })
            .unwrap_or_else(|| panic!("no {path}"));
        let flags = package.exports()[export].flags.0;
        let (sound, end) = package.read_native::<usagi_pkg::Sound>(export, 1).unwrap();
        assert_eq!(end, package.export_data(export).len());
        (flags, sound)
    }

    #[test]
    fn audio_import_makes_a_sound() {
        let text = "class A extends Object;\n\
            #exec AUDIO IMPORT FILE=\"sounds\\cow\\WALK.wav\" NAME=\"walknc\" GROUP=\"Cow\"\n\
            #exec NEW PUBLIC SOUND FILE=Sounds/Cow/walk.wav\n";
        let package = run(29, text).unwrap();
        let (flags, walknc) = sound(&package, "Cow.walknc");
        // `RF_Public | RF_Standalone`, and what the package's objects have.
        assert_eq!(flags, 0x000F_0004);
        // The name as a package loaded before spells it.
        assert_eq!(
            package.names()[walknc.file_type.0 as usize].name.as_ref(),
            "WAV"
        );
        assert_eq!(walknc.likelihood, Some(1.0));
        assert_eq!(walknc.data.items, b"RIFF....WAVE");
        // Named after the file; only public.
        let (flags, walk) = sound(&package, "walk");
        assert_eq!(flags, 0x0007_0004);
        assert_eq!(walk.data.items, b"RIFF....WAVE");
        // Without a likelihood before licensee version 2.
        let package = run(0, text).unwrap();
        assert_eq!(sound(&package, "walk").1.likelihood, None);
    }

    #[test]
    fn what_can_go_wrong() {
        for (line, error) in [
            (
                "#exec AUDIO IMPORT FILE=Sounds\\Cow\\walk.wav PACKAGE=Other",
                "it makes an object in package `Other`, which isn't saved with `Mod`",
            ),
            ("#exec NEW SOUND", "the sound has no name"),
            (
                "#exec AUDIO IMPORT FILE=Sounds\\Cow\\walk.ogg",
                "Unrecognized sound format 'ogg'",
            ),
            (
                "#exec AUDIO IMPORT FILE=Sounds\\run.wav",
                "there's no file `Sounds\\run.wav` in",
            ),
            (
                "#exec AUDIO IMPORT FILE=Sounds\\Cow\\walk.wav\n#exec AUDIO IMPORT FILE=Sounds\\Cow\\walk.wav",
                "there's an object `walk` in `Mod` already",
            ),
            (
                "#exec MESH IMPORT MESH=M ANIVFILE=a.3d",
                "`#exec MESH IMPORT MESH=M ANIVFILE=a.3d` isn't supported yet (`MESH IMPORT`)",
            ),
            (
                "#exec new TrueTypeFontFactory Name=F",
                "there are no fonts to find \"MS Sans Serif\" in",
            ),
        ] {
            let text = format!("class A extends Object;\n{line}\n");
            let got = run(0, &text).unwrap_err();
            assert!(got.contains(error), "{line}: {got}");
        }
        // OBJ LOAD, and what UCC runs nothing for, make nothing.
        let package = run(
            0,
            "class A extends Object;\n#exec OBJ LOAD FILE=A.utx\n#exec MESHMAP NEW MESHMAP=A\n",
        )
        .unwrap();
        assert!(package.exports().is_empty());
    }

    /// Package `Moo`, with a sound `Grp.Klaxon` and a group `Snd`.
    fn moo(licensee: u16) -> Package {
        let mut moo = PackageEditor::create("Moo", 0x9E2A_83C1, 128, licensee).unwrap();
        let engine = moo
            .import("Core", "Package", ObjectRef::Null, "Engine")
            .unwrap();
        let sound = moo.import("Core", "Class", engine, "Sound").unwrap();
        let group = moo.group("Grp").unwrap();
        moo.add_empty(sound, group, "Klaxon", ObjectFlags(0x000F_0004));
        moo.group("Snd").unwrap();
        let mut moo =
            Package::from_bytes(&moo.to_bytes(&Packages::new(Vec::new())).unwrap()).unwrap();
        moo.name = "Moo".into();
        moo
    }

    fn paths(package: &Package) -> Vec<String> {
        (0..package.exports().len())
            .map(|i| package.path(ObjectRef::Export(i)).unwrap())
            .collect()
    }

    #[test]
    fn obj_load_into_this_package_merges_the_file() {
        let packages = game(0);
        let (_dir, folder) = folder();
        let textures = folder.parent().unwrap().join("Textures");
        std::fs::create_dir_all(&textures).unwrap();
        let bytes = PackageEditor::new(Arc::new(moo(0)))
            .to_bytes(&packages)
            .unwrap();
        std::fs::write(textures.join("moo.UTX"), bytes).unwrap();
        // By its path, from the package's folder; a group made already is
        // used.
        let mut builder = Builder::new(Arc::clone(&packages), "Mod", Vec::new())
            .unwrap()
            .with_folder(folder);
        let first = Box::leak(Box::new(source(
            "class A extends Object;\n#exec AUDIO IMPORT FILE=Sounds\\Cow\\walk.wav GROUP=Snd\n\
             #exec obj load file=\"..\\Textures\\Moo.utx\" package=mod\n",
        )));
        builder.run_execs(first).unwrap();
        assert!(builder.paths.contains_key("mod.grp.klaxon"));
        let bytes = builder.editor.to_bytes(&packages).unwrap();
        let package = Package::from_bytes(&bytes).unwrap();
        assert_eq!(paths(&package), ["Snd", "Snd.walk", "Grp", "Grp.Klaxon"]);
        // By its name, among the packages.
        packages.add(moo(0));
        let mut cow = moo(0);
        cow.name = "Cow".into();
        packages.add(cow);
        let run = |text: &str| {
            let mut builder = Builder::new(Arc::clone(&packages), "Mod", Vec::new()).unwrap();
            let source = Box::leak(Box::new(source(text)));
            builder
                .run_execs(source)
                .map(|()| builder.editor.exports().len())
        };
        assert_eq!(
            run("class A extends Object;\n#exec OBJ LOAD FILE=Moo.uax PACKAGE=Mod\n").unwrap(),
            3
        );
        // Loaded again, as several classes of a mod do: nothing more.
        assert_eq!(
            run(
                "class A extends Object;\n#exec OBJ LOAD FILE=Moo.uax PACKAGE=Mod\n\
                 #exec OBJ LOAD FILE=moo.uax PACKAGE=Mod\n"
            )
            .unwrap(),
            3
        );
        for (line, error) in [
            (
                "#exec OBJ LOAD FILE=Moo.uax PACKAGE=Mod.Grp",
                "into a group isn't supported yet",
            ),
            (
                "#exec OBJ LOAD FILE=.uax PACKAGE=Mod",
                "there's no file to load",
            ),
            (
                "#exec OBJ LOAD FILE=Pig.uax PACKAGE=Mod",
                "there's no package `Pig` to load",
            ),
            (
                "#exec OBJ LOAD FILE=Moo.uax PACKAGE=Mod\n#exec OBJ LOAD FILE=Cow.uax PACKAGE=Mod",
                "Grp.Klaxon is in Mod already",
            ),
        ] {
            let got = run(&format!("class A extends Object;\n{line}\n"))
                .unwrap_err()
                .message;
            assert!(got.contains(error), "{line}: {got}");
        }
    }

    #[test]
    fn a_file_needs_a_folder() {
        let packages = game(0);
        let mut builder = Builder::new(packages, "Mod", Vec::new()).unwrap();
        let source = Box::leak(Box::new(source(
            "class A extends Object;\n#exec AUDIO IMPORT FILE=a.wav\n",
        )));
        let error = builder.run_execs(source).unwrap_err().message;
        assert!(
            error.contains("there's no folder to find `a.wav` in"),
            "{error}"
        );
    }
}
