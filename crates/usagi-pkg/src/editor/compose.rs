//! Making a package from objects of other packages
//! ([`PackageEditor::compose`]): how a merge of two versions of a package is
//! written.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use super::{Data, MergeMap, MergedNames, NameIndex, Placement, Then, write_parts_with};
use crate::archive::{NameRef, SaveHooks, Saver};
use crate::diff::key;
use crate::resave::Parts;
use crate::{
    AnimSeq, Error, Level, MeshAnimation, Names, ObjectRef, Package, PackageEditor, Packages,
    Result,
};

/// An object to put in a package made by [`PackageEditor::compose`]: export
/// `export` of `package`, whose properties are declared in `packages`.
#[derive(Clone)]
pub struct Pick<'a> {
    pub packages: &'a Packages,
    pub package: &'a Arc<Package>,
    pub export: usize,
    /// For an animation set (`Engine.MeshAnimation`): the sequences to make
    /// it of, in order, each with its keys, from any package; the rest of
    /// it (its properties and skeleton) is its own. `None`: its own
    /// sequences.
    pub sequences: Option<Vec<Sequence<'a>>>,
}

impl<'a> Pick<'a> {
    /// Export `export` of `package`, as it is.
    pub fn new(packages: &'a Packages, package: &'a Arc<Package>, export: usize) -> Pick<'a> {
        Pick {
            packages,
            package,
            export,
            sequences: None,
        }
    }
}

/// A sequence of an animation set (`Engine.MeshAnimation`), with its keys:
/// sequence `index` of export `export` of `package`.
#[derive(Clone, Copy)]
pub struct Sequence<'a> {
    pub packages: &'a Packages,
    pub package: &'a Arc<Package>,
    pub export: usize,
    pub index: usize,
}

/// Whether export `export` is an animation set (`Engine.MeshAnimation`).
fn is_animation(package: &Package, export: usize) -> bool {
    package
        .full_path(package.exports()[export].class)
        .is_some_and(|class| class.eq_ignore_ascii_case("Engine.MeshAnimation"))
}

/// Export `export` of `package`, an animation set, read.
fn animation(packages: &Packages, package: &Arc<Package>, export: usize) -> Result<MeshAnimation> {
    let reference = || package.reference(ObjectRef::Export(export));
    if !is_animation(package, export) {
        return Err(Error::Unwritable(format!(
            "{} isn't an animation set: it has no sequences to choose",
            reference()
        )));
    }
    let (_, start) = packages
        .parts(package, export)?
        .native
        .expect("an animation set's data is read by its type");
    Ok(package
        .read_native::<MeshAnimation>(export, start)
        .expect("read once already")
        .0)
}

/// An animation set's skeleton, by what's the same in any package: each
/// bone's name (lowercase), flags and parent.
fn skeleton(package: &Package, animation: &MeshAnimation) -> Vec<(String, u32, i32)> {
    animation
        .ref_bones
        .iter()
        .map(|bone| {
            (
                package.name(bone.name.0 as usize).to_lowercase(),
                bone.flags,
                bone.parent,
            )
        })
        .collect()
}

/// How many broken references an error lists before it says how many more
/// there are.
const LISTED: usize = 10;

/// Hooks that note the objects written, and change nothing.
#[derive(Default)]
struct Recorder(Mutex<Vec<ObjectRef>>);

impl SaveHooks for Recorder {
    fn object(&self, object: ObjectRef) -> ObjectRef {
        self.0.lock().expect("not poisoned").push(object);
        object
    }
}

/// Hooks that note the names and objects written, and write `0` for each.
#[derive(Default)]
struct Blank(Mutex<(Vec<NameRef>, Vec<ObjectRef>)>);

impl SaveHooks for Blank {
    fn object(&self, object: ObjectRef) -> ObjectRef {
        self.0.lock().expect("not poisoned").1.push(object);
        ObjectRef::Null
    }

    fn name(&self, name: NameRef) -> NameRef {
        self.0.lock().expect("not poisoned").0.push(name);
        NameRef(0)
    }
}

/// Export `export`'s native data (after its tagged properties) as its type
/// writes it at offset 0 with every name and object `0`, and the names
/// (lowercase) and objects (as references) it holds, in order: what's the
/// same in two packages whose tables are in different orders. `None` if it
/// has no native data that a type writes, or it can't be read that way.
pub(crate) fn canonical_native(
    packages: &Packages,
    package: &Arc<Package>,
    export: usize,
) -> Option<(Vec<u8>, Vec<String>, Vec<String>)> {
    let parts = packages.parts(package, export).ok()?;
    let (write, start) = parts.native?;
    let blank = Arc::new(Blank::default());
    let mut ar = Saver::new(
        package.summary.version(),
        package.summary.licensee_version(),
    )
    .hooked(Some(Arc::clone(&blank) as Arc<dyn SaveHooks>));
    write(package, &mut ar, export, start).expect("read once already");
    let (names, objects) = std::mem::take(&mut *blank.0.lock().expect("not poisoned"));
    let names = names
        .iter()
        .map(|name| package.name(name.0 as usize).to_lowercase())
        .collect();
    let objects = objects.iter().map(|o| package.reference(*o)).collect();
    Some((ar.into_bytes(), names, objects))
}

/// Names that are all `0`: for data written only to see what it refers to.
struct AnyNames;

impl Names for AnyNames {
    fn index(&mut self, _: &str) -> Result<i32> {
        Ok(0)
    }
}

/// The objects export `export`'s data refers to, read as `parts`, in the
/// order they're written, and as often as they are. The objects of its
/// volatile properties ([`VOLATILE_PROPERTIES`](crate::volatile)) aren't
/// included: the engine never uses them as saved, and a reference in one to
/// an object that's left out is written as none.
fn recorded(
    packages: &Packages,
    package: &Arc<Package>,
    export: usize,
    parts: &Parts,
) -> Vec<ObjectRef> {
    let side = crate::diff::Side {
        packages,
        package,
        exports: None,
    };
    let parts = Parts {
        empty: parts.empty,
        frame: parts.frame.clone(),
        tags: parts
            .tags
            .iter()
            .filter(|tag| crate::diff::volatile_reason(&side, export, &tag.name).is_none())
            .cloned()
            .collect(),
        native: parts.native,
    };
    let recorder = Arc::new(Recorder::default());
    let at = Placement {
        version: package.summary.version(),
        licensee: package.summary.licensee_version(),
        offset: 0,
    };
    write_parts_with(
        package,
        export,
        &parts,
        Arc::clone(&recorder) as Arc<dyn SaveHooks>,
        &mut AnyNames,
        at,
        None,
    );
    let mut objects = recorder.0.lock().expect("not poisoned");
    std::mem::take(&mut *objects)
}

impl Packages {
    /// The objects export `export` of `package` refers to in its data (its
    /// state frame, tagged properties and native data), each once, in the
    /// order they're first written: those it needs. What the export table
    /// says of it (its class, outer and the struct it extends) isn't
    /// included, nor are the objects of its volatile properties
    /// ([`VOLATILE_PROPERTIES`](crate::volatile::VOLATILE_PROPERTIES)).
    ///
    /// # Errors
    ///
    /// As [`PackageEditor::merge`] refuses an export: what can't be read
    /// this way (a class, a property declaration, data no type reads, a tag
    /// whose value is bytes that may hold names or objects), and data that
    /// doesn't read.
    pub fn references(&self, package: &Arc<Package>, export: usize) -> Result<Vec<ObjectRef>> {
        let parts = self.parts(package, export)?;
        let mut seen = HashSet::new();
        Ok(recorded(self, package, export, &parts)
            .into_iter()
            .filter(|object| *object != ObjectRef::Null && seen.insert(*object))
            .collect())
    }
}

/// Native data written in place of a pick's own: its level's or animation
/// set's, made again here.
enum Replacement {
    Level(Box<Level>),
    Animation(Arc<MeshAnimation>),
}

impl Replacement {
    fn write(&self, ar: &mut Saver) {
        match self {
            Replacement::Level(level) => ar.put(Level::clone(level)),
            Replacement::Animation(set) => ar.put(MeshAnimation::clone(set)),
        }
    }
}

/// Whether export `export` is a level (`Engine.Level`).
fn is_level(package: &Package, export: usize) -> bool {
    package
        .full_path(package.exports()[export].class)
        .is_some_and(|class| class.eq_ignore_ascii_case("Engine.Level"))
}

/// A source package's level: the export, the level read, and where its
/// native data starts.
struct SourceLevel {
    export: usize,
    level: Level,
}

/// A package [`PackageEditor::compose`] takes objects from.
struct Source<'a> {
    packages: &'a Packages,
    package: &'a Arc<Package>,
    /// Its levels' actors, by export.
    actors: HashSet<usize>,
    levels: Vec<SourceLevel>,
}

impl PackageEditor {
    /// A package with the summary of `like` (its name, flags, versions and
    /// generations, but a new GUID) whose exports are the objects `picks`,
    /// in that order, each written again by its type, as
    /// [`merge`](PackageEditor::merge) writes them. Its imports are those
    /// the picks use, and its names those of every package picked from.
    ///
    /// A pick's references to objects of its own package become references
    /// to the pick of the same class and path, from whichever package: two
    /// versions of a package can be put together. The levels (`Engine.Level`)
    /// are made again: a level's actors are those of its own package that
    /// are picked, in its order, then the picks from other packages that
    /// are actors of their package's level, in the order of the picks.
    ///
    /// # Errors
    ///
    /// [`Error::Unwritable`] if `like`'s version isn't every pick's, two
    /// picks have the same class and path, a pick can't be written this way
    /// (as [`merge`](PackageEditor::merge) refuses it), or a pick refers to
    /// an object of its own package that isn't picked (but for a level's
    /// actors): the error lists them. [`Error::InvalidData`] if a pick's data
    /// doesn't read.
    pub fn compose<'a>(like: &Arc<Package>, picks: &[Pick<'a>]) -> Result<PackageEditor> {
        let (version, licensee) = (like.summary.version(), like.summary.licensee_version());
        // The packages picked from, each once, and which each pick is from.
        let mut sources: Vec<Source> = Vec::new();
        let mut source_of = |packages: &'a Packages, package: &'a Arc<Package>| {
            let found = sources
                .iter()
                .position(|source| Arc::ptr_eq(source.package, package));
            found.unwrap_or_else(|| {
                sources.push(Source {
                    packages,
                    package,
                    actors: HashSet::new(),
                    levels: Vec::new(),
                });
                sources.len() - 1
            })
        };
        let mut from = Vec::with_capacity(picks.len());
        // For each pick, where each of its sequences is from, if it has them.
        let mut sequences_from: Vec<Vec<usize>> = Vec::with_capacity(picks.len());
        for pick in picks {
            from.push(source_of(pick.packages, pick.package));
            sequences_from.push(
                pick.sequences
                    .iter()
                    .flatten()
                    .map(|q| source_of(q.packages, q.package))
                    .collect(),
            );
        }
        for source in &mut sources {
            let package = source.package;
            if (
                package.summary.version(),
                package.summary.licensee_version(),
            ) != (version, licensee)
            {
                return Err(Error::Unwritable(format!(
                    "{} is version {} (licensee {}), not {version} (licensee {licensee})",
                    package.name,
                    package.summary.version(),
                    package.summary.licensee_version()
                )));
            }
        }
        let parts = picks
            .iter()
            .map(|pick| pick.packages.parts(pick.package, pick.export))
            .collect::<Result<Vec<_>>>()?;
        // The animation sets of picks made of chosen sequences, and of the
        // sequences' packages, read once each by (source, export).
        let mut animations: HashMap<(usize, usize), MeshAnimation> = HashMap::new();
        for (i, pick) in picks.iter().enumerate() {
            let Some(sequences) = &pick.sequences else {
                continue;
            };
            let wanted = std::iter::once((from[i], pick.packages, pick.package, pick.export))
                .chain(
                    sequences
                        .iter()
                        .zip(&sequences_from[i])
                        .map(|(q, &s)| (s, q.packages, q.package, q.export)),
                );
            for (s, packages, package, export) in wanted {
                if let std::collections::hash_map::Entry::Vacant(entry) =
                    animations.entry((s, export))
                {
                    entry.insert(animation(packages, package, export)?);
                }
            }
            let bones = skeleton(pick.package, &animations[&(from[i], pick.export)]);
            for (q, &s) in sequences.iter().zip(&sequences_from[i]) {
                let set = &animations[&(s, q.export)];
                let reference = || q.package.reference(ObjectRef::Export(q.export));
                if q.index >= set.sequences.len().min(set.moves.len()) {
                    return Err(Error::Unwritable(format!(
                        "{} has no sequence {}",
                        reference(),
                        q.index
                    )));
                }
                if skeleton(q.package, set) != bones {
                    return Err(Error::Unwritable(format!(
                        "{}'s skeleton isn't {}'s: its sequences can't be put in it",
                        reference(),
                        pick.package.reference(ObjectRef::Export(pick.export))
                    )));
                }
            }
        }

        // Every source's levels, picked or not: their actors are put in the
        // level picked.
        for source in &mut sources {
            let package = source.package;
            for export in (0..package.exports().len()).filter(|&e| is_level(package, e)) {
                let (_, start) = source
                    .packages
                    .parts(package, export)?
                    .native
                    .expect("a level's data is read by its type");
                let (level, _) = package
                    .read_native::<Level>(export, start)
                    .expect("read once already");
                source
                    .actors
                    .extend(level.actors.iter().filter_map(|a| match a {
                        ObjectRef::Export(i) => Some(*i),
                        _ => None,
                    }));
                source.levels.push(SourceLevel { export, level });
            }
        }

        // Where each pick goes, by its key.
        let mut placed: HashMap<(String, String), usize> = HashMap::new();
        for (i, pick) in picks.iter().enumerate() {
            if placed.insert(key(pick.package, pick.export), i).is_some() {
                return Err(Error::Unwritable(format!(
                    "{} is picked twice",
                    pick.package.reference(ObjectRef::Export(pick.export))
                )));
            }
        }
        // Each source's exports, where they are here, if they're picked.
        let mut exports: Vec<Vec<ObjectRef>> = sources
            .iter()
            .map(|source| vec![ObjectRef::Null; source.package.exports().len()])
            .collect();
        for (s, source) in sources.iter().enumerate() {
            for (i, slot) in exports[s].iter_mut().enumerate() {
                if let Some(&at) = placed.get(&key(source.package, i)) {
                    *slot = ObjectRef::Export(at);
                }
            }
        }

        // What each pick refers to: everything must be here, but a level's
        // actors.
        // A pick made of chosen sequences refers to what its other data
        // and those sequences do (their notifies' objects, in their own
        // packages).
        let mut broken = Vec::new();
        let mut uses: Vec<Vec<(usize, ObjectRef)>> = Vec::with_capacity(picks.len());
        for (i, (pick, parts)) in picks.iter().zip(&parts).enumerate() {
            let export = &pick.package.exports()[pick.export];
            let mut objects = vec![export.class, export.outer, export.super_struct];
            let own_parts;
            let parts = match &pick.sequences {
                Some(_) => {
                    own_parts = Parts {
                        empty: parts.empty,
                        frame: parts.frame.clone(),
                        tags: parts.tags.clone(),
                        native: None,
                    };
                    &own_parts
                }
                None => parts,
            };
            objects.extend(recorded(pick.packages, pick.package, pick.export, parts));
            let mut objects: Vec<(usize, ObjectRef)> =
                objects.into_iter().map(|o| (from[i], o)).collect();
            for (q, &s) in pick.sequences.iter().flatten().zip(&sequences_from[i]) {
                let sequence = &animations[&(s, q.export)].sequences[q.index];
                objects.extend(
                    sequence
                        .notifies
                        .iter()
                        .filter_map(|notify| notify.object)
                        .map(|object| (s, object)),
                );
            }
            let level = is_level(pick.package, pick.export);
            for &(s, object) in &objects {
                let ObjectRef::Export(j) = object else {
                    continue;
                };
                let actor = level && s == from[i] && sources[s].actors.contains(&j);
                if exports[s][j] == ObjectRef::Null && !actor {
                    let package = sources[s].package;
                    broken.push(format!(
                        "{} refers to {}, which isn't in the package",
                        pick.package.reference(ObjectRef::Export(pick.export)),
                        package.reference(object)
                    ));
                }
            }
            uses.push(objects);
        }
        broken.dedup();
        if !broken.is_empty() {
            let more = broken.len().saturating_sub(LISTED);
            broken.truncate(LISTED);
            if more > 0 {
                broken.push(format!("and {more} more"));
            }
            return Err(Error::Unwritable(broken.join("; ")));
        }

        // Nothing can fail from here on.
        let mut editor = PackageEditor::new(Arc::clone(like));
        editor.tables.names.clear();
        editor.tables.imports.clear();
        editor.tables.exports.clear();
        editor.data.clear();
        editor.names = NameIndex::of(&editor.tables.names);
        let mut maps = Vec::with_capacity(sources.len());
        for (s, source) in sources.iter().enumerate() {
            let package = source.package;
            let names: Vec<i32> = package
                .names()
                .iter()
                .map(|entry| editor.name(&entry.name) as i32)
                .collect();
            let mut by_name = HashMap::new();
            for (i, entry) in package.names().iter().enumerate() {
                by_name.entry(entry.name.to_ascii_lowercase()).or_insert(i);
            }
            // The imports used, in the source's order.
            let mut used = vec![false; package.imports().len()];
            for &(from, object) in uses.iter().flatten() {
                if let (true, ObjectRef::Import(j)) = (from == s, object) {
                    used[j] = true;
                }
            }
            let mut imports = vec![ObjectRef::Null; package.imports().len()];
            for (j, used) in used.into_iter().enumerate() {
                if used {
                    editor.merge_import(package, j, &mut imports);
                }
            }
            maps.push(Arc::new(MergeMap {
                names,
                by_name,
                imports,
                exports: std::mem::take(&mut exports[s]),
            }));
        }

        // Each level's actors here: its own that are picked, then the
        // picks that are actors of another package's level.
        let mut levels: HashMap<(usize, usize), Level> = HashMap::new();
        for (s, source) in sources.iter().enumerate() {
            for SourceLevel { export, level } in &source.levels {
                let map = &maps[s];
                let mut actors: Vec<ObjectRef> = level
                    .actors
                    .iter()
                    .filter(|actor| match actor {
                        ObjectRef::Export(j) => map.exports[*j] != ObjectRef::Null,
                        _ => true,
                    })
                    .map(|actor| map.object(*actor))
                    .collect();
                let mut listed: HashSet<ObjectRef> = actors.iter().copied().collect();
                for (i, pick) in picks.iter().enumerate() {
                    let other = &sources[from[i]];
                    let here = ObjectRef::Export(i);
                    if from[i] != s && other.actors.contains(&pick.export) && listed.insert(here) {
                        actors.push(here);
                    }
                }
                let made = Level {
                    actors_max: actors.len() as i32,
                    actors,
                    model: map.object(level.model),
                    first_deleted: map.object(level.first_deleted),
                    text_blocks: level.text_blocks.iter().map(|b| map.object(*b)).collect(),
                    ..level.clone()
                };
                levels.insert((s, *export), made);
            }
        }

        // Each animation set made of chosen sequences, here.
        let mut made: HashMap<usize, Arc<MeshAnimation>> = HashMap::new();
        for (i, pick) in picks.iter().enumerate() {
            let Some(sequences) = &pick.sequences else {
                continue;
            };
            let own = &animations[&(from[i], pick.export)];
            let map = &maps[from[i]];
            let mut set = MeshAnimation {
                internal_version: own.internal_version,
                ref_bones: own
                    .ref_bones
                    .iter()
                    .map(|bone| crate::NamedBone {
                        name: map.name(bone.name),
                        ..*bone
                    })
                    .collect(),
                moves: Vec::with_capacity(sequences.len()),
                sequences: Vec::with_capacity(sequences.len()),
            };
            for (q, &s) in sequences.iter().zip(&sequences_from[i]) {
                let source = &animations[&(s, q.export)];
                let map = &maps[s];
                let sequence = &source.sequences[q.index];
                set.moves.push(source.moves[q.index].clone());
                set.sequences.push(AnimSeq {
                    name: map.name(sequence.name),
                    groups: sequence.groups.iter().map(|g| map.name(*g)).collect(),
                    notifies: sequence
                        .notifies
                        .iter()
                        .map(|notify| crate::AnimNotify {
                            function: map.name(notify.function),
                            object: notify.object.map(|o| map.object(o)),
                            ..*notify
                        })
                        .collect(),
                    ..sequence.clone()
                });
            }
            made.insert(i, Arc::new(set));
        }

        for (i, (pick, parts)) in picks.iter().zip(parts).enumerate() {
            let s = from[i];
            let map = Arc::clone(&maps[s]);
            let export = &pick.package.exports()[pick.export];
            let name = pick.package.names()[export.object_name].name.to_string();
            let (package, index) = (Arc::clone(pick.package), pick.export);
            let replacement = levels
                .get(&(s, index))
                .cloned()
                .map(|level| Replacement::Level(Box::new(level)))
                .or_else(|| made.get(&i).cloned().map(Replacement::Animation));
            let super_struct = map.object(export.super_struct);
            editor.push(
                map.object(export.class),
                map.object(export.outer),
                &name,
                export.flags,
                Data::New(Box::new(move |offset| {
                    let hooks = Arc::new(Then {
                        map: Arc::clone(&map),
                        then: None,
                    });
                    let mut names = MergedNames { hooks: &hooks };
                    let at = Placement {
                        version,
                        licensee,
                        offset,
                    };
                    let native = replacement
                        .as_ref()
                        .map(|r| move |ar: &mut Saver| r.write(ar));
                    let native = native.as_ref().map(|f| f as &dyn Fn(&mut Saver));
                    Ok(write_parts_with(
                        &package,
                        index,
                        &parts,
                        hooks.clone(),
                        &mut names,
                        at,
                        native,
                    ))
                })),
            );
            let last = editor.tables.exports.len() - 1;
            editor.tables.exports[last].super_struct = super_struct;
        }
        Ok(editor)
    }
}
