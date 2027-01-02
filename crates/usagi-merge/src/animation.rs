//! Animation sets (`Engine.MeshAnimation`) merged by sequence. A set holds
//! every sequence of a skeleton in one object, so two branches that each add
//! animations change the same object. When both changed a set, and nothing
//! of it but its sequences differs between them (its properties and
//! skeleton are the same), it's split: each sequence that differs is an
//! object of the merge, chosen on its own, and the set is made again of the
//! sequences chosen.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use usagi_pkg::archive::{NameRef, SaveHooks, Saver, Serialize};
use usagi_pkg::diff::{PropertyDiff, Side as DiffSide, diff};
use usagi_pkg::{AnimSeq, MeshAnimation, MotionChunk, ObjectRef, Package};

use crate::model::{Auto, Change, Object, Version};

/// The class split.
pub const CLASS: &str = "Engine.MeshAnimation";

/// An animation set split into its sequences.
#[derive(Debug, Clone)]
pub struct Animation {
    /// Its path.
    pub path: String,
    /// Its export in ours and theirs.
    pub exports: [usize; 2],
    /// For each of ours' and theirs' sequences, its object in
    /// [`Merge::objects`](crate::Merge::objects) if it differs.
    pub objects: [Vec<Option<usize>>; 2],
    /// The exports the notifies of ours' sequences that don't differ refer
    /// to: they're kept.
    pub(crate) kept: Vec<usize>,
}

/// What a sequence object is a sequence of.
#[derive(Debug, Clone)]
pub struct SequenceOf {
    /// Its set, an index into [`Merge::animations`](crate::Merge::animations).
    pub animation: usize,
    /// Its name, as ours (or theirs) spells it.
    pub name: String,
    /// The exports its notifies refer to, on ours and theirs.
    pub(crate) objects: [Vec<usize>; 2],
}

/// Hooks that note the names and objects written, and write `0` for each:
/// what's the same in two packages whose tables are in different orders.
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

/// A set of a version, read.
struct Set<'a> {
    package: &'a Arc<Package>,
    animation: MeshAnimation,
    /// Each sequence's index, by its name (lowercase).
    by_name: HashMap<String, usize>,
}

impl Set<'_> {
    /// Sequence `index` as it's the same in any package: its bytes with
    /// every name and object `0`, the names (lowercase) and objects (as
    /// references) it holds, and its keys' bytes.
    fn canonical(&self, index: usize) -> (Vec<u8>, Vec<String>, Vec<String>, Vec<u8>) {
        let package = self.package;
        let saver = || {
            Saver::new(
                package.summary.version(),
                package.summary.licensee_version(),
            )
        };
        let blank = Arc::new(Blank::default());
        let mut ar = saver().hooked(Some(Arc::clone(&blank) as Arc<dyn SaveHooks>));
        let mut sequence = self.animation.sequences[index].clone();
        sequence.serialize(&mut ar).expect("a saver can't fail");
        let (names, objects) = std::mem::take(&mut *blank.0.lock().expect("not poisoned"));
        let mut keys = saver();
        let mut chunk = self.animation.moves[index].clone();
        chunk.serialize(&mut keys).expect("a saver can't fail");
        (
            ar.into_bytes(),
            names
                .iter()
                .map(|n| package.name(n.0 as usize).to_lowercase())
                .collect(),
            objects.iter().map(|o| package.reference(*o)).collect(),
            keys.into_bytes(),
        )
    }

    fn name(&self, index: usize) -> String {
        let name = self.animation.sequences[index].name;
        self.package.name(name.0 as usize).to_string()
    }

    /// The exports sequence `index`'s notifies refer to.
    fn objects(&self, index: usize) -> Vec<usize> {
        self.animation.sequences[index]
            .notifies
            .iter()
            .filter_map(|n| match n.object {
                Some(ObjectRef::Export(i)) => Some(i),
                _ => None,
            })
            .collect()
    }

    /// Sequence `index` described, for showing what changed: by field.
    fn describe(&self, index: usize) -> Vec<(&'static str, String)> {
        let sequence: &AnimSeq = &self.animation.sequences[index];
        let chunk: &MotionChunk = &self.animation.moves[index];
        let package = self.package;
        let groups: Vec<&str> = sequence
            .groups
            .iter()
            .map(|g| package.name(g.0 as usize))
            .collect();
        let keys: usize = chunk
            .anim_tracks
            .iter()
            .map(|t| t.key_quat.len().max(t.key_pos.len()))
            .sum();
        let notifies: Vec<String> = sequence
            .notifies
            .iter()
            .map(|n| {
                let what = match n.object {
                    Some(o) if o != ObjectRef::Null => package.reference(o),
                    _ => package.name(n.function.0 as usize).to_string(),
                };
                format!("{} at {}", what, n.time)
            })
            .collect();
        vec![
            ("Start frame", sequence.start_frame.to_string()),
            ("Frames", sequence.num_frames.to_string()),
            ("Rate", sequence.rate.to_string()),
            ("Groups", groups.join(", ")),
            ("Notifies", notifies.join("; ")),
            ("Length", chunk.track_time.to_string()),
            ("Bones", chunk.anim_tracks.len().to_string()),
            ("Keys", keys.to_string()),
        ]
    }

    /// Its skeleton, by what's the same in any package.
    fn skeleton(&self) -> Vec<(String, u32, i32)> {
        self.animation
            .ref_bones
            .iter()
            .map(|b| {
                (
                    self.package.name(b.name.0 as usize).to_lowercase(),
                    b.flags,
                    b.parent,
                )
            })
            .collect()
    }
}

/// Export `export` of `version`, an animation set, read; `None` if it
/// can't be, or two of its sequences have one name.
fn read(version: &Version, export: usize) -> Option<Set<'_>> {
    let start = version.package.native_start(export).ok()?;
    let (animation, _) = version
        .package
        .read_native::<MeshAnimation>(export, start)
        .ok()?;
    if animation.moves.len() != animation.sequences.len() {
        return None;
    }
    let mut by_name = HashMap::new();
    for (i, sequence) in animation.sequences.iter().enumerate() {
        let name = version
            .package
            .name(sequence.name.0 as usize)
            .to_lowercase();
        if by_name.insert(name, i).is_some() {
            return None;
        }
    }
    Some(Set {
        package: &version.package,
        animation,
        by_name,
    })
}

/// Whether ours' and theirs' sets differ only in their native data.
fn only_native_differs(ours: &Version, theirs: &Version, exports: [usize; 2]) -> bool {
    let ours_exports = [exports[0]];
    let theirs_exports = [exports[1]];
    let d = diff(
        &DiffSide {
            packages: &ours.packages,
            package: &ours.package,
            exports: Some(&ours_exports),
        },
        &DiffSide {
            packages: &theirs.packages,
            package: &theirs.package,
            exports: Some(&theirs_exports),
        },
    );
    d.exports.iter().all(|e| {
        e.properties.iter().all(PropertyDiff::is_volatile)
            && e.flags.is_none()
            && e.super_struct.is_none()
            && e.old.is_some()
            && e.new.is_some()
    })
}

/// What a side did to a sequence, from the base (`None`: not there).
fn change<T: PartialEq>(base: &Option<T>, side: &Option<T>) -> Change {
    match (base, side) {
        (None, None) => Change::Unchanged,
        (None, Some(_)) => Change::Added,
        (Some(_), None) => Change::Removed,
        (Some(b), Some(s)) if b == s => Change::Unchanged,
        _ => Change::Changed,
    }
}

/// The fields of a sequence that differ from `from` to `to`, as property
/// changes, and whether anything else (its keys, a notify) does.
fn fields(
    from: Option<(&Set, usize)>,
    to: Option<(&Set, usize)>,
    differs: bool,
) -> (Vec<PropertyDiff>, bool) {
    let from = from.map(|(set, i)| set.describe(i)).unwrap_or_default();
    let to = to.map(|(set, i)| set.describe(i)).unwrap_or_default();
    let mut changes = Vec::new();
    let names: Vec<&'static str> = from.iter().chain(&to).map(|(n, _)| *n).collect();
    let mut seen = Vec::new();
    for name in names {
        if seen.contains(&name) {
            continue;
        }
        seen.push(name);
        let value = |fields: &[(&'static str, String)]| {
            fields
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.clone())
        };
        let (old, new) = (value(&from), value(&to));
        if old != new {
            changes.push(PropertyDiff {
                name: name.to_string(),
                old,
                new,
                volatile: None,
            });
        }
    }
    let other = differs && changes.is_empty();
    (changes, other)
}

/// Splits the animation sets both sides changed differently (with `base`;
/// without one, that differ) into their sequences, where only their
/// sequences differ: `objects` loses each set and gains its sequences that
/// differ. Returns the sets split, which the sequence objects index.
pub(crate) fn split(
    base: Option<&Version>,
    ours: &Version,
    theirs: &Version,
    objects: &mut Vec<Object>,
) -> Vec<Animation> {
    let mut animations = Vec::new();
    let mut kept = Vec::with_capacity(objects.len());
    for object in std::mem::take(objects) {
        match split_one(base, ours, theirs, &object, animations.len()) {
            Some((animation, sequences)) => {
                animations.push(animation);
                kept.extend(sequences);
            }
            None => kept.push(object),
        }
    }
    *objects = kept;
    animations
}

fn split_one(
    base: Option<&Version>,
    ours: &Version,
    theirs: &Version,
    object: &Object,
    index: usize,
) -> Option<(Animation, Vec<Object>)> {
    if !object.class.eq_ignore_ascii_case(CLASS) || object.auto != Auto::Conflict {
        return None;
    }
    let exports = [object.ours?, object.theirs?];
    let base_set = match base {
        Some(base) => Some(read(base, object.base?)?),
        None => None,
    };
    if base.is_some()
        && (object.ours_change, object.theirs_change) != (Change::Changed, Change::Changed)
    {
        return None;
    }
    let (ours_set, theirs_set) = (read(ours, exports[0])?, read(theirs, exports[1])?);
    if ours_set.skeleton() != theirs_set.skeleton()
        || ours_set.animation.internal_version != theirs_set.animation.internal_version
        || !only_native_differs(ours, theirs, exports)
    {
        return None;
    }
    // Every name, in ours' order, then theirs', then the base's.
    let mut names: Vec<String> = Vec::new();
    let mut listed = std::collections::HashSet::new();
    for set in [Some(&ours_set), Some(&theirs_set), base_set.as_ref()]
        .into_iter()
        .flatten()
    {
        for i in 0..set.animation.sequences.len() {
            if listed.insert(set.name(i).to_lowercase()) {
                names.push(set.name(i));
            }
        }
    }
    let mut animation = Animation {
        path: object.path.clone(),
        exports,
        objects: [
            vec![None; ours_set.animation.sequences.len()],
            vec![None; theirs_set.animation.sequences.len()],
        ],
        kept: Vec::new(),
    };
    let mut sequences = Vec::new();
    for name in names {
        let key = name.to_lowercase();
        let at = |set: Option<&Set>| set.and_then(|s| s.by_name.get(&key).copied());
        let (b, o, t) = (
            at(base_set.as_ref()),
            at(Some(&ours_set)),
            at(Some(&theirs_set)),
        );
        let canonical =
            |set: Option<&Set>, i: Option<usize>| set.zip(i).map(|(s, i)| s.canonical(i));
        let (bc, oc, tc) = (
            canonical(base_set.as_ref(), b),
            canonical(Some(&ours_set), o),
            canonical(Some(&theirs_set), t),
        );
        let (ours_change, theirs_change, auto) = match base {
            Some(_) => {
                let (oc_, tc_) = (change(&bc, &oc), change(&bc, &tc));
                let auto = match (oc_, tc_) {
                    (Change::Unchanged, Change::Unchanged) => None,
                    (_, Change::Unchanged) => Some(Auto::Ours),
                    (Change::Unchanged, _) => Some(Auto::Theirs),
                    (Change::Removed, Change::Removed) => Some(Auto::Same),
                    (Change::Removed, _) | (_, Change::Removed) => Some(Auto::Conflict),
                    _ if oc == tc => Some(Auto::Same),
                    _ => Some(Auto::Conflict),
                };
                (oc_, tc_, auto)
            }
            None => match (&oc, &tc) {
                (Some(_), None) => (Change::Added, Change::Unchanged, Some(Auto::Conflict)),
                (None, Some(_)) => (Change::Unchanged, Change::Added, Some(Auto::Conflict)),
                _ if oc == tc => (Change::Unchanged, Change::Unchanged, None),
                _ => (Change::Changed, Change::Changed, Some(Auto::Conflict)),
            },
        };
        let Some(auto) = auto else {
            // The same on both sides: kept, as ours has it.
            if let Some(o) = o {
                animation.kept.extend(ours_set.objects(o));
            }
            continue;
        };
        let (ours_properties, ours_other, theirs_properties, theirs_other) = match &base_set {
            Some(base_set) => {
                let (op, oo) = fields(pair_of(base_set, b), pair_of(&ours_set, o), bc != oc);
                let (tp, to) = fields(pair_of(base_set, b), pair_of(&theirs_set, t), bc != tc);
                (op, oo, tp, to)
            }
            None => {
                let (op, oo) = fields(pair_of(&ours_set, o), pair_of(&theirs_set, t), oc != tc);
                (op, oo, Vec::new(), false)
            }
        };
        sequences.push(Object {
            class: object.class.clone(),
            path: format!("{}.{name}", object.path),
            base: b,
            ours: o,
            theirs: t,
            ours_change,
            theirs_change,
            auto,
            group: 0,
            ours_properties,
            theirs_properties,
            ours_other,
            theirs_other,
            sequence: Some(SequenceOf {
                animation: index,
                name,
                objects: [
                    o.map(|o| ours_set.objects(o)).unwrap_or_default(),
                    t.map(|t| theirs_set.objects(t)).unwrap_or_default(),
                ],
            }),
        });
    }
    Some((animation, sequences))
}

fn pair_of<'s, 'a>(set: &'s Set<'a>, index: Option<usize>) -> Option<(&'s Set<'a>, usize)> {
    index.map(|i| (set, i))
}
