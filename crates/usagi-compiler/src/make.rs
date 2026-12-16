//! Compiling a package from its `Classes` folder, as `ucc make` does it:
//! the sources in UCC's order, the config UCC read, and the packages before
//! it in `EditPackages`. Used by `usagi-compile` and `usagi build`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use usagi_core::source::decode;
use usagi_runtime::Game;
use usagi_runtime::ini::Ini;

use crate::cache::{Cache, Digest, Entry, Fingerprint, Hasher, patch_crcs};
use crate::{Builder, Source};

/// The packages `ucc make` had loaded before it stopped loading config
/// (`GUglyHackFlags |= 64`, `Editor/Src/UMakeCommandlet.cpp:48`): only their
/// classes read their config properties from the `.ini` files.
const CONFIG_PACKAGES: [&str; 4] = ["core", "engine", "editor", "unrealed"];

/// What compiling the packages of one `EditPackages` list has in common.
pub struct Make<'a> {
    pub game: &'a Game,
    /// `EditPackages`, in order.
    pub edit_packages: &'a [String],
    /// The `.ini` UCC reads, and the user's.
    pub system_ini: &'a Ini,
    pub user_ini: Option<&'a Ini>,
    /// Leave out what can't be resolved, instead of failing.
    pub lenient: bool,
    /// Fail on what UCC would compile but may compile differently from one
    /// build to another: an object reference that several objects match
    /// (S025). Otherwise it's a warning.
    pub strict: bool,
    /// The build of UCC whose code is written.
    pub target: crate::Target,
    /// Dumps of UCC's global tables (see `Builder::with_global_tables`).
    pub global_order: Vec<String>,
    pub global_names: Vec<String>,
    pub global_objects: Vec<String>,
    /// The packages read so far, kept for the next package to compile, as
    /// UCC keeps them loaded from one package to the next; with the folder
    /// the compiled packages are written to, which comes first on its
    /// paths.
    loaded: std::sync::Mutex<Option<(PathBuf, Arc<usagi_pkg::Packages>)>>,
    /// The packages `#exec OBJ LOAD` lines have loaded so far, in order. UCC
    /// keeps them loaded from one package to the next, and a bare name in
    /// code (`Font'SmallFont'`) finds objects in them.
    obj_loaded: std::sync::Mutex<Vec<String>>,
    /// How many palettes `#exec TEXTURE IMPORT` has made in the packages
    /// compiled so far, which names the next (see `Builder::with_palettes`).
    palettes: std::sync::Mutex<u32>,
    /// The font files and folders the project names, looked in before the
    /// system's (`with_fonts`).
    fonts: Vec<PathBuf>,
    /// Those fonts and the system's, read when a package first needs them.
    font_library: std::sync::OnceLock<Arc<usagi_io::FontLibrary>>,
    /// Packages' sources being parsed ahead of their turn
    /// (`parse_ahead`), by their `Classes` folder: none while they're still
    /// being parsed.
    ahead: Arc<Ahead>,
    /// Where packages compiled before are kept, to be used again when
    /// nothing they were made from has changed (`with_cache`).
    cache: Option<Cache>,
    /// The interfaces of the packages compiled (or used again) so far.
    interfaces: std::sync::Mutex<HashMap<String, Digest>>,
    /// The packages the interfaces' declarations are looked up in: not the
    /// build's, so that looking changes nothing the build sees. With the
    /// packages compiled so far.
    probe: std::sync::Mutex<Option<(PathBuf, Arc<usagi_pkg::Packages>)>>,
    /// The checksums of compiled classes' script texts, by lowercase path,
    /// with the package each was worked out from.
    crcs: std::sync::Mutex<HashMap<String, (Arc<usagi_pkg::Package>, u32)>>,
}

/// A package's source files, each read and parsed: what it warns about, the
/// packages its `#exec OBJ LOAD` lines load, the objects it refers to by
/// their paths, what it does that UCC reads otherwise than it looks (S026,
/// a warning, or an error in strict mode), and the source.
type Parsed = Vec<(
    Vec<String>,
    Vec<String>,
    Vec<ObjectReference>,
    Vec<Misread>,
    Result<Source, String>,
)>;

/// A number whose exponent UCC doesn't read (S026): where, `file:line`, and
/// what the lint says of it.
struct Misread {
    at: String,
    message: String,
}

/// An object a source file refers to by its path (`SoundGroup'Pkg.Name'`),
/// with where: `file:line`.
struct ObjectReference {
    at: String,
    class: String,
    path: String,
}

#[derive(Default)]
struct Ahead {
    parsed: std::sync::Mutex<HashMap<PathBuf, Option<Parsed>>>,
    done: std::sync::Condvar,
}

impl<'a> Make<'a> {
    /// Compiling the packages of `edit_packages` for `game`, with the
    /// `.ini` files UCC reads.
    pub fn new(
        game: &'a Game,
        edit_packages: &'a [String],
        system_ini: &'a Ini,
        user_ini: Option<&'a Ini>,
    ) -> Self {
        Make {
            game,
            edit_packages,
            system_ini,
            user_ini,
            lenient: false,
            strict: false,
            target: crate::Target::default(),
            global_order: Vec::new(),
            global_names: Vec::new(),
            global_objects: Vec::new(),
            loaded: std::sync::Mutex::default(),
            obj_loaded: std::sync::Mutex::default(),
            palettes: std::sync::Mutex::default(),
            fonts: Vec::new(),
            font_library: std::sync::OnceLock::new(),
            ahead: Arc::default(),
            cache: None,
            interfaces: std::sync::Mutex::default(),
            probe: std::sync::Mutex::default(),
            crcs: std::sync::Mutex::default(),
        }
    }

    /// The checksum of the script text of the compiled class at `path`, as
    /// `Builder` works it out for a class of another package, once for each
    /// version of its package.
    fn script_crc(&self, packages: &usagi_pkg::Packages, path: &str) -> u32 {
        let key = path.to_lowercase();
        let package = key.split('.').next().and_then(|p| packages.get(p));
        if let Some(package) = &package
            && let Some((of, crc)) = self.crcs.lock().expect("lock").get(&key)
            && Arc::ptr_eq(of, package)
        {
            return *crc;
        }
        let crc = crate::build::compiled_script_crc(packages, path);
        if let Some(package) = package {
            self.crcs.lock().expect("lock").insert(key, (package, crc));
        }
        crc
    }

    /// Finds the fonts `#exec NEW TrueTypeFontFactory` asks for in `fonts`
    /// (files, or folders of them) before the system's.
    pub fn with_fonts(mut self, fonts: Vec<PathBuf>) -> Self {
        self.fonts = fonts;
        self
    }

    /// The fonts, read the first time they're needed.
    fn font_library(&self) -> Arc<usagi_io::FontLibrary> {
        Arc::clone(self.font_library.get_or_init(|| {
            Arc::new(usagi_io::FontLibrary::new(
                &self.fonts,
                &usagi_io::FontLibrary::system_folders(),
            ))
        }))
    }

    /// Keeps the packages it compiles in `dir`, and uses one again instead
    /// of compiling it when its sources, the `.ini` files, the compiler and
    /// what it can see of the packages it looked into are what they were
    /// (see `docs/COMPILER.md`).
    pub fn with_cache(mut self, dir: PathBuf) -> Self {
        self.cache = Some(Cache::new(dir));
        self
    }

    /// Starts reading and parsing the sources in each of `folders` (the
    /// `Classes` folders of the packages to compile), in order, on another
    /// thread, so that a package's sources are ready when its turn comes.
    /// What they say is still said when the package is compiled.
    pub fn parse_ahead(&self, folders: Vec<PathBuf>) {
        {
            let mut parsed = self.ahead.parsed.lock().expect("lock");
            for folder in &folders {
                parsed.entry(folder.clone()).or_insert(None);
            }
        }
        let ahead = Arc::clone(&self.ahead);
        std::thread::spawn(move || {
            for folder in folders {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    parse_folder(&folder)
                }));
                let mut parsed = ahead.parsed.lock().expect("lock");
                match result {
                    Ok(result) => {
                        parsed.insert(folder, Some(result));
                    }
                    // Parsed again when it's needed, where it panics again.
                    Err(_) => {
                        parsed.remove(&folder);
                    }
                }
                ahead.done.notify_all();
            }
        });
    }

    /// The sources in `classes`, parsed ahead or now.
    fn parsed(&self, classes: &Path) -> Parsed {
        let mut parsed = self.ahead.parsed.lock().expect("lock");
        loop {
            match parsed.get(classes) {
                None => break,
                Some(None) => parsed = self.ahead.done.wait(parsed).expect("lock"),
                Some(Some(_)) => {
                    return parsed.remove(classes).flatten().expect("parsed ahead");
                }
            }
        }
        drop(parsed);
        parse_folder(classes)
    }

    /// The packages, read from the game's paths with `out` first, shared
    /// by every package compiled into `out`.
    fn packages(&self, out: &Path) -> Arc<usagi_pkg::Packages> {
        self.packages_in(&self.loaded, out)
    }

    /// A set of packages read from the game's paths with `out` first, kept
    /// in `loaded` for the packages compiled into `out`.
    fn packages_in(
        &self,
        loaded: &std::sync::Mutex<Option<(PathBuf, Arc<usagi_pkg::Packages>)>>,
        out: &Path,
    ) -> Arc<usagi_pkg::Packages> {
        let mut loaded = loaded.lock().expect("the packages");
        if let Some((dir, packages)) = &*loaded
            && dir == out
        {
            return Arc::clone(packages);
        }
        let mut paths = self.game.paths.clone();
        paths.insert(
            0,
            usagi_pkg::SearchPath {
                dir: out.to_path_buf(),
                extension: ".u".into(),
            },
        );
        let packages = Arc::new(usagi_pkg::Packages::new(paths));
        *loaded = Some((out.to_path_buf(), Arc::clone(&packages)));
        packages
    }

    /// Compiles package `name`, whose sources are in `classes`, and writes
    /// `<out>/<name>.u`, which later packages find first. `warn` gets what
    /// the sources do that is ignored, and `progress` the lines UCC prints
    /// for each class (`Builder::with_progress`). Returns the file.
    ///
    /// # Errors
    ///
    /// A message with the source file, if one has an `#exec` other than
    /// `OBJ LOAD FILE=`, can't be parsed, or the package can't be built.
    pub fn package(
        &self,
        name: &str,
        classes: &Path,
        out: &Path,
        warn: &mut dyn FnMut(String),
        progress: &mut dyn FnMut(&str),
    ) -> Result<PathBuf, String> {
        let index = self
            .edit_packages
            .iter()
            .position(|p| p.eq_ignore_ascii_case(name))
            .unwrap_or(self.edit_packages.len());
        let parsed = self.parsed(classes);
        let mut sources = Vec::new();
        let mut references = Vec::new();
        let mut obj_loaded = self.obj_loaded.lock().expect("lock");
        for (warnings, loads, objects, misread, source) in parsed {
            for warning in warnings {
                warn(warning);
            }
            for Misread { at, message } in misread {
                if self.strict {
                    return Err(format!("{at}: error: {message}"));
                }
                warn(format!("{at}: warning: {message}"));
            }
            references.extend(objects);
            for package in loads {
                if !obj_loaded.iter().any(|p| p.eq_ignore_ascii_case(&package)) {
                    obj_loaded.push(package);
                }
            }
            sources.push(source?);
        }
        let obj_loaded = obj_loaded.clone();
        // The palettes this package's textures make are counted on from
        // those of the packages before it, as UCC counts them.
        let first_palette = {
            let mut palettes = self.palettes.lock().expect("lock");
            let first = *palettes;
            *palettes += palettes_made(&sources, name, &package_folder(classes));
            first
        };
        let visible: Vec<String> = self.edit_packages[..index].to_vec();
        let config_packages: Vec<String> = visible
            .iter()
            .filter(|p| CONFIG_PACKAGES.contains(&p.to_lowercase().as_str()))
            .cloned()
            .collect();
        // Compiled packages go first on the search path, so later ones see them.
        let packages = self.packages(out);
        check_references(name, &references, &packages, self.strict, warn)?;
        let file = out.join(format!("{name}.u"));
        let cached = self.cache.as_ref();
        let key = cached.map(|cache| {
            self.key(
                cache,
                name,
                classes,
                out,
                &sources,
                &obj_loaded,
                &visible,
                first_palette,
            )
        });
        let reused = match (cached, key) {
            (Some(cache), Some(key)) => {
                cache
                    .load(name, key)
                    .into_iter()
                    .find_map(|(bytes, entry)| {
                        let bytes = self.reuse(name, out, &packages, bytes, &entry)?;
                        Some((bytes, entry))
                    })
            }
            _ => None,
        };
        if let Some((bytes, entry)) = reused {
            if std::env::var("USAGI_BUILD_TRACE").is_ok_and(|v| v == "cache") {
                eprintln!("cache: {name}: reused");
            }
            std::fs::write(&file, &bytes).map_err(|e| format!("{}: error: {e}", file.display()))?;
            let written = self.written(name, &bytes)?;
            self.remember(name, out, &file, written.clone(), Some(entry.interface));
            packages.add(written);
            return Ok(file);
        }
        let queries = Arc::new(std::sync::Mutex::new(Vec::new()));
        if cached.is_some() {
            packages.record_requests();
        }
        let mut builder = Builder::new(Arc::clone(&packages), name, visible)
            .map_err(|e| error_line(classes, e))?
            .with_global_order(self.global_order.clone())
            .with_global_tables(self.global_names.clone(), self.global_objects.clone())
            .with_obj_loaded(obj_loaded)
            .with_folder(package_folder(classes))
            .with_palettes(first_palette)
            .with_config(
                Some(self.system_ini.clone()),
                self.user_ini.cloned(),
                config_packages,
            )
            .with_queries(Arc::clone(&queries))
            .with_progress(progress);
        if self.lenient {
            builder = builder.lenient();
        }
        builder = builder.with_target(self.target);
        // The system's fonts are read only for a package that draws one.
        if !true_type_fonts(&sources, name).is_empty() {
            builder = builder.with_fonts(self.font_library());
        }
        let built = builder.build(&sources);
        let requests = packages.requests();
        packages.stop_recording();
        let editor = built.map_err(|e| error_line(classes, e))?;
        let bytes = editor
            .to_bytes(&packages)
            .map_err(|e| format!("{}: error: {e}", file.display()))?;
        std::fs::write(&file, &bytes).map_err(|e| format!("{}: error: {e}", file.display()))?;
        // The later packages see it as it was written, as they would read
        // it from the file.
        let written = self.written(name, &bytes)?;
        if let (Some(cache), Some(key)) = (cached, key) {
            let interface = self.remember(name, out, &file, written.clone(), None);
            packages.add(written);
            // Kept unless its own package was only partly made when it looked
            // an object up by the order packages were loaded in, or it asked
            // for its own package before adding it, which found what was
            // there before.
            let own = name.to_lowercase();
            let read_own = requests.iter().find_map(|request| match request {
                usagi_pkg::Request::Get(other) if *other == own => Some(true),
                usagi_pkg::Request::Add(added) if *added == own => Some(false),
                _ => None,
            });
            if queries.lock().expect("lock").is_empty() && read_own != Some(true) {
                let requests = requests
                    .into_iter()
                    .map(|request| {
                        let fingerprint = match &request {
                            usagi_pkg::Request::Get(other) => {
                                self.fingerprint(other, name, out, &packages)
                            }
                            usagi_pkg::Request::Add(_) => Fingerprint::Missing,
                        };
                        (request, fingerprint)
                    })
                    .collect();
                let entry = Entry {
                    interface,
                    requests,
                };
                // Kept only if working the checksums out again would leave it
                // as it is.
                let mut crc = |path: &str| self.script_crc(&packages, path);
                if patch_crcs(&bytes, name, &mut crc).as_deref() == Ok(&bytes[..]) {
                    cache.store(name, key, &bytes, &entry);
                }
            }
        } else {
            packages.add(written);
        }
        Ok(file)
    }

    /// The package in `bytes`, named `name`.
    fn written(&self, name: &str, bytes: &[u8]) -> Result<usagi_pkg::Package, String> {
        let mut written =
            usagi_pkg::Package::from_bytes(bytes).map_err(|e| format!("{name}: error: {e}"))?;
        written.name = name.to_string();
        Ok(written)
    }

    /// What package `name`, compiled into `out` and written to `file`, is
    /// to the packages compiled after it: its interface, worked out unless
    /// it's known. Returns it.
    fn remember(
        &self,
        name: &str,
        out: &Path,
        file: &Path,
        package: usagi_pkg::Package,
        known: Option<Digest>,
    ) -> Digest {
        let probe = self.packages_in(&self.probe, out);
        let package = probe.add(package);
        let interface = known.unwrap_or_else(|| crate::cache::interface(&package, &probe));
        self.interfaces
            .lock()
            .expect("lock")
            .insert(name.to_lowercase(), interface);
        if let (Some(cache), Some(file)) = (&self.cache, Fingerprint::of_file(file)) {
            cache.remember_interface(&file, interface);
        }
        interface
    }

    /// What package `name` is now, to package `own` being compiled into
    /// `out`, for its cache entry.
    fn fingerprint(
        &self,
        name: &str,
        own: &str,
        out: &Path,
        packages: &usagi_pkg::Packages,
    ) -> Fingerprint {
        // There's none of its own while it's compiled.
        if name.eq_ignore_ascii_case(own) {
            return Fingerprint::Missing;
        }
        if let Some(&interface) = self
            .interfaces
            .lock()
            .expect("lock")
            .get(&name.to_lowercase())
        {
            return Fingerprint::Interface(interface);
        }
        if packages.is_loaded(name) == Some(false) {
            return Fingerprint::Missing;
        }
        let Some(file) = packages
            .locate(name)
            .and_then(|path| Fingerprint::of_file(&path))
        else {
            return Fingerprint::Missing;
        };
        let (Some(cache), true) = (
            &self.cache,
            self.edit_packages
                .iter()
                .any(|p| p.eq_ignore_ascii_case(name)),
        ) else {
            return file;
        };
        if let Some(interface) = cache.interface_of(&file) {
            return Fingerprint::Interface(interface);
        }
        let probe = self.packages_in(&self.probe, out);
        match probe.get(name) {
            Some(package) => {
                let interface = crate::cache::interface(&package, &probe);
                cache.remember_interface(&file, interface);
                Fingerprint::Interface(interface)
            }
            None => file,
        }
    }

    /// The key of package `name`'s cache entries: what it's compiled from
    /// besides the packages it asks for.
    #[allow(clippy::too_many_arguments)]
    fn key(
        &self,
        cache: &Cache,
        name: &str,
        classes: &Path,
        out: &Path,
        sources: &[Source],
        obj_loaded: &[String],
        visible: &[String],
        first_palette: u32,
    ) -> Digest {
        let mut hasher = Hasher::new();
        hasher.str(&format!("palette {first_palette}"));
        hasher.str(&cache.compiler);
        hasher.str(&name.to_lowercase());
        hasher.str(&out.display().to_string());
        hasher.str(&format!("{:?}", self.game.paths));
        for list in [
            visible,
            obj_loaded,
            &self.global_order[..],
            &self.global_names[..],
            &self.global_objects[..],
        ] {
            hasher.str(&list.len().to_string());
            for item in list {
                hasher.str(item);
            }
        }
        hasher.str(if self.lenient { "lenient" } else { "strict" });
        hasher.str(&format!("{:?}", self.target));
        hasher.bytes(&self.system_ini.to_bytes());
        match self.user_ini {
            Some(ini) => hasher.bytes(&ini.to_bytes()),
            None => hasher.str("no user ini"),
        }
        let mut files = Vec::new();
        source_files(classes, &mut files);
        hasher.str(&files.len().to_string());
        for (file, source) in files.iter().zip(sources) {
            hasher.str(&file.strip_prefix(classes).unwrap_or(file).to_string_lossy());
            hasher.str(&source.text);
        }
        // The font files its fonts are drawn from.
        for font in true_type_fonts(sources, name) {
            hasher.str(&font.font_name);
            match self
                .font_library()
                .find(&font.font_name, font.style, font.italic)
            {
                Ok(found) => {
                    hasher.str(&found.path.display().to_string());
                    hasher.bytes(&found.bytes);
                }
                Err(_) => hasher.str("no font"),
            }
            // The files its characters are read from.
            for file in
                crate::exec::character_files(&package_folder(classes), &font.path, &font.wildcard)
            {
                hasher.str(&file.display().to_string());
                match std::fs::read(&file) {
                    Ok(bytes) => hasher.bytes(&bytes),
                    Err(_) => hasher.str("no file"),
                }
            }
        }
        // What the `#exec` lines import.
        let folder = package_folder(classes);
        for file in imported_files(sources, name) {
            hasher.str(&file);
            match crate::exec::resolve(&folder, &file).and_then(|p| std::fs::read(p).ok()) {
                Some(bytes) => hasher.bytes(&bytes),
                None => hasher.str("no file"),
            }
        }
        hasher.finish()
    }

    /// Package `name`'s bytes kept in the cache, as compiling it now would
    /// make them, if nothing it was made from has changed: the packages it
    /// asked for are what they were. Asks for them again, in the same
    /// order, so that the same packages are loaded, in the same order, as
    /// compiling it would; then works out the checksums of the script texts
    /// its classes depend on again.
    fn reuse(
        &self,
        name: &str,
        out: &Path,
        packages: &usagi_pkg::Packages,
        bytes: Vec<u8>,
        entry: &Entry,
    ) -> Option<Vec<u8>> {
        use usagi_pkg::Request;
        for (request, was) in &entry.requests {
            if let Request::Get(other) = request
                && self.fingerprint(other, name, out, packages) != *was
            {
                if std::env::var("USAGI_BUILD_TRACE").is_ok_and(|v| v == "cache") {
                    eprintln!("cache: {name}: {other} changed");
                }
                return None;
            }
        }
        let mut own = Some(self.written(name, &bytes).ok()?);
        for (request, _) in &entry.requests {
            match request {
                Request::Get(other) => {
                    packages.get(other);
                }
                // Where compiling it adds the package as it's made.
                Request::Add(added) if added.eq_ignore_ascii_case(name) => {
                    if let Some(own) = own.take() {
                        packages.add(own);
                    }
                }
                Request::Add(_) => {}
            }
        }
        let mut crc = |path: &str| self.script_crc(packages, path);
        patch_crcs(&bytes, name, &mut crc).ok()
    }
}

/// Warns about the object references that several objects match, as S025
/// does, or in strict mode fails on the first. References to the package
/// being made, `name`, aren't checked: its objects are being made.
fn check_references(
    name: &str,
    references: &[ObjectReference],
    packages: &usagi_pkg::Packages,
    strict: bool,
    warn: &mut dyn FnMut(String),
) -> Result<(), String> {
    for reference in references {
        let package = reference.path.split('.').next().unwrap_or_default();
        if package.eq_ignore_ascii_case(name) {
            continue;
        }
        let found = (packages.objects_named(&reference.class, &reference.path)).unwrap_or_default();
        if found.len() < 2 {
            continue;
        }
        let message =
            usagi_core::project_lint::ambiguity(&reference.class, &reference.path, &found);
        if strict {
            return Err(format!("{}: error: {message}", reference.at));
        }
        warn(format!("{}: warning: {message}", reference.at));
    }
    Ok(())
}

/// `e` as a line of the build's output: `path:line: error: message`, or
/// `path: error: message` without a line. An error in no file is in the
/// package's `classes` folder.
fn error_line(classes: &Path, e: crate::CompileError) -> String {
    let file = e.file.as_deref().unwrap_or(classes);
    match e.line {
        Some(line) => format!("{}:{line}: error: {}", file.display(), e.message),
        None => format!("{}: error: {}", file.display(), e.message),
    }
}

/// Why `file`, whose text is `text`, couldn't be parsed, as a line of the
/// build's output.
fn parse_error(file: &Path, text: &str, e: usagi_core::ParsingError) -> String {
    let (offset, message) = match e {
        usagi_core::ParsingError::PestError(e) => {
            let offset = match e.location {
                pest::error::InputLocation::Pos(p) => p,
                pest::error::InputLocation::Span((start, _)) => start,
            };
            (Some(offset), e.variant.message().to_string())
        }
        other => (None, format!("{other:?}")),
    };
    let e = crate::CompileError {
        message,
        file: Some(file.to_path_buf()),
        line: offset.map(|offset| usagi_core::LineIndex::new(text).line(offset)),
    };
    error_line(file, e)
}

/// Reads and parses each source file in `classes`, all at once, in the
/// order UCC imports them.
fn parse_folder(classes: &Path) -> Parsed {
    let mut files = Vec::new();
    source_files(classes, &mut files);
    let precedences = usagi_core::Precedences::stock();
    // The package is the folder the `Classes` folder is in.
    let package = classes
        .parent()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    use rayon::prelude::*;
    files
        .par_iter()
        .map(|file| {
            let mut warnings = Vec::new();
            let mut loads = Vec::new();
            let mut references = Vec::new();
            let mut misread = Vec::new();
            let source = (|| {
                let bytes =
                    std::fs::read(file).map_err(|e| format!("{}: error: {e}", file.display()))?;
                let text = decode(&bytes);
                check_execs(file, &text, &package, &mut |w| warnings.push(w), &mut |p| {
                    loads.push(p)
                })?;
                let parsed = usagi_core::parse_program_with_precedences(
                    &text,
                    &Default::default(),
                    &precedences,
                )
                .map_err(|e| parse_error(file, &text, e))?;
                let lines = usagi_core::LineIndex::new(&text);
                let at = |start| format!("{}:{}", file.display(), lines.line(start));
                for error in &parsed.errors {
                    if error.lint == Some(usagi_core::Lint::MisreadExponent) {
                        misread.push(Misread {
                            at: at(error.span.start),
                            message: error.message.clone(),
                        });
                    }
                }
                for reference in parsed.symbols.object_references() {
                    references.push(ObjectReference {
                        at: at(reference.span.start),
                        class: reference.class.clone(),
                        path: reference.path.clone(),
                    });
                }
                Ok(Source {
                    path: file.clone(),
                    text,
                    program: parsed.program,
                })
            })();
            (warnings, loads, references, misread, source)
        })
        .collect()
}

/// The folder of the package whose `Classes` folder is `classes`.
fn package_folder(classes: &Path) -> PathBuf {
    classes.parent().unwrap_or(classes).to_path_buf()
}

/// The files the `#exec` lines of package `package`'s sources import or
/// load into it, as they name them, in order.
fn imported_files(sources: &[Source], package: &str) -> Vec<String> {
    use crate::exec::Command;
    let mut files = Vec::new();
    for source in sources {
        for line in crate::exec::exec_lines(&source.text) {
            let file = match crate::exec::command(&line.command, package) {
                Command::New { file, .. } | Command::TextureImport { file, .. }
                    if !file.is_empty() =>
                {
                    file
                }
                Command::Load {
                    file,
                    package: Some(into),
                } if crate::exec::is_this_package(&into, package) => file,
                _ => continue,
            };
            if !file.is_empty() {
                files.push(file);
            }
        }
    }
    files
}

/// The factory properties of the `#exec NEW TrueTypeFontFactory` lines of
/// package `package`'s sources, in order.
fn true_type_fonts(sources: &[Source], package: &str) -> Vec<usagi_io::TrueTypeOptions> {
    use crate::exec::Command;
    let mut fonts = Vec::new();
    for source in sources {
        for line in crate::exec::exec_lines(&source.text) {
            if let Command::New {
                class, parameters, ..
            } = crate::exec::command(&line.command, package)
                && class.eq_ignore_ascii_case("TrueTypeFontFactory")
            {
                fonts.push(crate::exec::true_type_options(&parameters));
            }
        }
    }
    fonts
}

/// How many palettes the `#exec TEXTURE IMPORT` lines of package
/// `package`'s sources make, which name those made after: two for each `P8`
/// texture (one the texture makes when it's made, which isn't kept, and its
/// own; see `Builder::import_texture`).
fn palettes_made(sources: &[Source], package: &str, folder: &Path) -> u32 {
    use crate::exec::Command;
    let mut count = 0;
    for source in sources {
        for line in crate::exec::exec_lines(&source.text) {
            if let Command::TextureImport {
                package: into,
                file,
                ..
            } = crate::exec::command(&line.command, package)
                && crate::exec::is_this_package(&into, package)
                && let Some(bytes) =
                    crate::exec::resolve(folder, &file).and_then(|p| std::fs::read(p).ok())
                && usagi_io::texture_factory(crate::exec::file_extension(&file), &bytes)
                    .is_ok_and(|image| image.format == usagi_pkg::TextureFormat::P8)
            {
                count += 2;
            }
        }
    }
    count
}

/// The package an `OBJ LOAD` loads: its `PACKAGE=`, or else the name of
/// its file (`FILE=..\Textures\Foo.utx` loads `Foo`).
pub(crate) fn loaded_package(file: &str, package: Option<&str>) -> Option<String> {
    if let Some(package) = package.filter(|p| !p.is_empty()) {
        return Some(package.to_string());
    }
    let name = file.rsplit(['\\', '/']).next().unwrap_or_default();
    let stem = name.split('.').next().unwrap_or_default();
    Some(stem.to_string()).filter(|s| !s.is_empty())
}

/// A folder's `.uc` files, and those of the folders in it, in the order UCC
/// imports them: `FindFiles` under Wine lists a folder's files sorted by
/// name with case folded to upper case.
fn source_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            source_files(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("uc"))
        {
            out.push(path);
        }
    }
    out.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_uppercase()));
}

/// Reads the `#exec` lines of `text`, a source file of package `package`,
/// as UCC does (see `exec`): warns about those it ignores, and those that
/// run nothing in UCC, and gives `load` the package each `OBJ LOAD` loads;
/// fails on any other.
fn check_execs(
    path: &Path,
    text: &str,
    package: &str,
    warn: &mut dyn FnMut(String),
    load: &mut dyn FnMut(String),
) -> Result<(), String> {
    use crate::exec::Command;
    for line in crate::exec::exec_lines(text) {
        let at = format!("{}:{}", path.display(), line.line);
        let text = &line.text;
        match crate::exec::command(&line.command, package) {
            // Merged into this package when the class is built. The file's
            // package isn't loaded as one of its own (its objects become
            // this package's), so a bare name doesn't find them there.
            Command::Load {
                package: Some(into),
                ..
            } if crate::exec::is_this_package(&into, package) => {}
            Command::Load { file, package } => {
                if let Some(package) = loaded_package(&file, package.as_deref()) {
                    load(package);
                }
                warn(format!(
                    "{at}: warning: ignoring `{text}`: packages are found without it"
                ));
            }
            Command::Nothing(why) => {
                warn(format!("{at}: warning: ignoring `{text}`: {why}"));
            }
            // Made when the class is built.
            Command::New { class, .. }
                if class.eq_ignore_ascii_case("Sound")
                    || class.eq_ignore_ascii_case("TrueTypeFontFactory") => {}
            Command::TextureImport { .. } => {}
            Command::New { class, .. } => {
                return Err(format!(
                    "{at}: error: `{text}` isn't supported yet (`NEW {class}`)"
                ));
            }
            Command::Other(words) => {
                return Err(format!(
                    "{at}: error: `{text}` isn't supported yet (`{words}`)"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_that_several_objects_match() {
        // `Snd.u`, with a sound `Fire` in two groups, and `Other` in one.
        let mut editor = usagi_pkg::PackageEditor::create("Snd", 0x9E2A_83C1, 128, 0).unwrap();
        let audio = editor
            .import("Core", "Package", usagi_pkg::ObjectRef::Null, "Audio")
            .unwrap();
        let sound = editor.import("Core", "Class", audio, "Sound").unwrap();
        let flags = usagi_pkg::ObjectFlags(0x0007_0004);
        for group in ["Tank1", "Tank2"] {
            let group = editor.group(group).unwrap();
            editor.add_empty(sound, group, "Fire", flags);
        }
        let group = editor.group("Tank1").unwrap();
        editor.add_empty(sound, group, "Other", flags);
        let packages = usagi_pkg::Packages::new(Vec::new());
        let snd = editor.snapshot(&packages).unwrap();
        packages.add(snd);

        let reference = |at: &str, path: &str| ObjectReference {
            at: at.to_string(),
            class: "Sound".to_string(),
            path: path.to_string(),
        };
        let references = [
            reference("A.uc:3", "Snd.Fire"),
            reference("A.uc:4", "Snd.Other"),
            reference("A.uc:5", "Snd.Tank1.Fire"),
            // The package being made isn't checked.
            reference("A.uc:6", "MyPkg.Fire"),
            reference("A.uc:7", "Snd.Fire"),
        ];
        let mut warnings = Vec::new();
        let check = |strict, warnings: &mut Vec<String>| {
            check_references("MyPkg", &references, &packages, strict, &mut |w| {
                warnings.push(w)
            })
        };
        check(false, &mut warnings).unwrap();
        let message = "`Sound'Snd.Fire'` matches 2 objects (Snd.Tank1.Fire, Snd.Tank2.Fire), \
            and UCC takes whichever it loaded last: write the full path of the one meant";
        assert_eq!(
            warnings,
            [
                format!("A.uc:3: warning: {message}"),
                format!("A.uc:7: warning: {message}")
            ]
        );
        // Strict: an error, at the first.
        let mut none = Vec::new();
        assert_eq!(
            check(true, &mut none).unwrap_err(),
            format!("A.uc:3: error: {message}")
        );
        assert!(none.is_empty());
    }

    #[test]
    fn object_references_are_found_in_the_sources() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("A.uc"),
            "class A extends Object;\n\ndefaultproperties\n{\n    S=Sound'Snd.Fire'\n}\n",
        )
        .unwrap();
        let parsed = parse_folder(dir.path());
        let (_, _, references, _, source) = &parsed[0];
        assert!(source.is_ok());
        let reference = &references[0];
        assert_eq!(
            (reference.class.as_str(), reference.path.as_str()),
            ("Sound", "Snd.Fire")
        );
        assert!(reference.at.ends_with("A.uc:5"), "{}", reference.at);
    }

    #[test]
    fn misread_exponents_are_found_in_the_sources() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("A.uc"),
            "class A extends Object;\n\nfunction float F()\n{\n    return 1.5E+3;\n}\n",
        )
        .unwrap();
        let parsed = parse_folder(dir.path());
        let (_, _, _, misread, source) = &parsed[0];
        assert!(source.is_ok());
        assert_eq!(misread.len(), 1);
        assert!(misread[0].at.ends_with("A.uc:5"), "{}", misread[0].at);
        assert_eq!(
            misread[0].message,
            "UCC reads `1.5E+3` as `1.5 + 3`, not 1.5e3"
        );
    }

    #[test]
    fn obj_loads_name_their_package() {
        for (file, package, loaded) in [
            ("UT2003Fonts.utx", None, Some("UT2003Fonts")),
            (r"..\KFMod254\Textures\2K4Menus.utx", None, Some("2K4Menus")),
            ("../Sounds/A.uax", Some("B"), Some("B")),
            ("A.uax", Some(""), Some("A")),
            ("", None, None),
            (".utx", None, None),
        ] {
            assert_eq!(loaded_package(file, package).as_deref(), loaded, "{file}");
        }
    }

    #[test]
    fn execs_give_the_packages_they_load() {
        let text = "class A extends Object;\n#exec OBJ LOAD FILE=Fonts.utx\n  #EXEC obj load file=\"Anims.ukx\"\n\
            #exec STATICMESH SETPROJECTION MESH=A AREAID=1\n";
        let (mut warnings, mut loads) = (Vec::new(), Vec::new());
        check_execs(
            Path::new("A.uc"),
            text,
            "P",
            &mut |w| warnings.push(w),
            &mut |p| loads.push(p),
        )
        .unwrap();
        assert_eq!(loads, ["Fonts", "Anims"]);
        assert_eq!(warnings.len(), 3);
        assert_eq!(
            warnings[2],
            "A.uc:4: warning: ignoring `#exec STATICMESH SETPROJECTION MESH=A AREAID=1`: \
             UCC runs nothing for it"
        );
        for (line, error) in [
            (
                "#exec MESH IMPORT MESH=M ANIVFILE=a.3d\n",
                "A.uc:1: error: `#exec MESH IMPORT MESH=M ANIVFILE=a.3d` isn't supported yet (`MESH IMPORT`)",
            ),
            (
                "#exec NEW StaticMesh FILE=A.ase\n",
                "A.uc:1: error: `#exec NEW StaticMesh FILE=A.ase` isn't supported yet (`NEW StaticMesh`)",
            ),
        ] {
            let got = check_execs(Path::new("A.uc"), line, "P", &mut |_| {}, &mut |_| {
                panic!("loads nothing")
            });
            assert_eq!(got.unwrap_err(), error);
        }
    }

    #[test]
    fn sounds_are_imported_and_their_files_listed() {
        let text = "class A extends Object;\n#exec AUDIO IMPORT FILE=Sounds\\A.wav\n\
            #exec OBJ LOAD FILE=B.uax\n#exec NEW SOUND NAME=Empty\n";
        let mut warnings = Vec::new();
        check_execs(
            Path::new("A.uc"),
            text,
            "P",
            &mut |w| warnings.push(w),
            &mut |_| {},
        )
        .unwrap();
        // Only the `OBJ LOAD` is ignored.
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        let source = Source {
            path: PathBuf::new(),
            text: text.to_string(),
            program: usagi_core::parse_program(text).unwrap().program,
        };
        assert_eq!(imported_files(&[source], "P"), [r"Sounds\A.wav"]);
        assert_eq!(
            package_folder(&Path::new("Game").join("P").join("Classes")),
            Path::new("Game").join("P")
        );
    }

    #[test]
    fn texture_imports_are_listed_and_their_palettes_counted() {
        let dir = tempfile::tempdir().unwrap();
        let textures = dir.path().join("Textures");
        std::fs::create_dir_all(&textures).unwrap();
        // A 1×1 PCX of 8 bits, which is P8, and a TGA, which isn't.
        let mut pcx = vec![0; 128];
        pcx[0] = 10;
        pcx[3] = 8;
        pcx[65] = 1;
        pcx[66] = 1;
        pcx.push(0);
        pcx.extend([0; 768]);
        std::fs::write(textures.join("A.pcx"), pcx).unwrap();
        let mut tga = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 32, 0];
        tga.extend([0; 4]);
        std::fs::write(textures.join("B.tga"), tga).unwrap();
        let text = "class A extends Object;\n#exec TEXTURE IMPORT FILE=Textures\\A.pcx\n\
            #exec TEXTURE IMPORT FILE=Textures\\B.tga\n\
            #exec TEXTURE IMPORT FILE=Textures\\A.pcx NAME=Again\n\
            #exec TEXTURE IMPORT FILE=Textures\\Gone.pcx\n\
            #exec TEXTURE IMPORT FILE=Textures\\A.pcx PACKAGE=Other\n";
        check_execs(
            Path::new("A.uc"),
            text,
            "P",
            &mut |w| panic!("{w}"),
            &mut |_| {},
        )
        .unwrap();
        let source = Source {
            path: PathBuf::new(),
            text: text.to_string(),
            program: usagi_core::parse_program(text).unwrap().program,
        };
        assert_eq!(
            imported_files(std::slice::from_ref(&source), "P"),
            [
                r"Textures\A.pcx",
                r"Textures\B.tga",
                r"Textures\A.pcx",
                r"Textures\Gone.pcx",
                r"Textures\A.pcx"
            ]
        );
        // Two for each P8 texture made in this package.
        assert_eq!(palettes_made(&[source], "P", dir.path()), 4);
    }

    #[test]
    fn files_loaded_into_this_package_are_merged() {
        let text = "class A extends Object;\n#exec OBJ LOAD FILE=..\\Textures\\T.utx PACKAGE=p\n\
            #exec OBJ LOAD FILE=U.utx PACKAGE=Other\n";
        let (mut warnings, mut loads) = (Vec::new(), Vec::new());
        check_execs(
            Path::new("A.uc"),
            text,
            "P",
            &mut |w| warnings.push(w),
            &mut |p| loads.push(p),
        )
        .unwrap();
        // Only the load into another package loads a package of its own,
        // and only it is ignored.
        assert_eq!(loads, ["Other"]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        let source = Source {
            path: PathBuf::new(),
            text: text.to_string(),
            program: usagi_core::parse_program(text).unwrap().program,
        };
        assert_eq!(imported_files(&[source], "P"), [r"..\Textures\T.utx"]);
    }
}
