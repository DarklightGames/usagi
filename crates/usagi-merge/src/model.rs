//! The three-way comparison: every object that differs between the base and
//! either side, what each side did to it, and what a merge does with it
//! unless told otherwise.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use usagi_pkg::diff::{ExportDiff, PropertyDiff, Side as DiffSide, diff};
use usagi_pkg::{Level, ObjectRef, Package, Packages, StructRef};

use crate::animation::{Animation, SequenceOf};
use crate::groups::{Facts, Rules};

/// One of the two versions being merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Ours,
    Theirs,
}

impl Side {
    pub fn other(self) -> Side {
        match self {
            Side::Ours => Side::Theirs,
            Side::Theirs => Side::Ours,
        }
    }
}

/// What one side did to an object, from the base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Unchanged,
    Added,
    Removed,
    Changed,
}

/// What a merge does with an object unless it's told otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Auto {
    /// Only ours changed it.
    Ours,
    /// Only theirs changed it.
    Theirs,
    /// Both changed it the same way.
    Same,
    /// Both changed it, differently (or, with no base, it differs).
    Conflict,
}

/// A version of the package, and the packages its properties are declared
/// in (the package itself first).
pub struct Version {
    /// How it's named on screen: `ours (main)`.
    pub label: String,
    pub package: Arc<Package>,
    pub packages: Packages,
    /// The file's bytes, written as they are when the merge takes all of
    /// one side.
    pub bytes: Arc<Vec<u8>>,
}

impl Version {
    /// `package` read from `bytes`, named `name`, with the game's packages
    /// found by `paths`.
    ///
    /// # Errors
    ///
    /// The bytes aren't a package.
    pub fn read(
        label: String,
        name: &str,
        bytes: Vec<u8>,
        paths: Vec<usagi_pkg::SearchPath>,
    ) -> Result<Version, String> {
        let mut package = Package::from_bytes(&bytes).map_err(|e| format!("{label}: {e}"))?;
        package.name = name.to_string();
        let packages = Packages::new(paths);
        let package = packages.add(package);
        Ok(Version {
            label,
            package,
            packages,
            bytes: Arc::new(bytes),
        })
    }

    fn side(&self) -> DiffSide<'_> {
        DiffSide {
            packages: &self.packages,
            package: &self.package,
            exports: None,
        }
    }
}

/// An object that differs between the base and either side: an export, or
/// a sequence of an animation set split into its sequences (see
/// [`crate::animation`]).
#[derive(Debug, Clone)]
pub struct Object {
    /// Its class, with its package: `Engine.Light`.
    pub class: String,
    /// Its path in the package, without the package's name: `Light12`.
    pub path: String,
    /// Its export in each version, if it's there (for a sequence, its index
    /// in its set).
    pub base: Option<usize>,
    pub ours: Option<usize>,
    pub theirs: Option<usize>,
    pub ours_change: Change,
    pub theirs_change: Change,
    pub auto: Auto,
    /// Its group, an index into [`Merge::groups`].
    pub group: usize,
    /// Its properties changed by each side, from the base (with no base,
    /// `ours_properties` is ours to theirs).
    pub ours_properties: Vec<PropertyDiff>,
    pub theirs_properties: Vec<PropertyDiff>,
    /// Whether each side changed its native data (or flags, or anything
    /// else not a property).
    pub ours_other: bool,
    pub theirs_other: bool,
    /// If it's a sequence, of what.
    pub sequence: Option<SequenceOf>,
}

impl Object {
    /// `Light'Light12'`: its class's name and its path; for a sequence,
    /// `Sequence'Set.Name'`.
    pub fn reference(&self) -> String {
        let class = match self.sequence {
            Some(_) => "Sequence",
            None => self.class.rsplit('.').next().unwrap_or(&self.class),
        };
        format!("{class}'{}'", self.path)
    }

    /// What it's listed under: its class, or for a sequence, its set.
    pub fn heading(&self) -> String {
        match &self.sequence {
            Some(sequence) => {
                let set = self.path.strip_suffix(&format!(".{}", sequence.name));
                format!("Sequences of {}", set.unwrap_or(&self.path))
            }
            None => self.class.clone(),
        }
    }

    /// How it's listed: its path, or for a sequence, its name.
    pub fn listed(&self) -> &str {
        match &self.sequence {
            Some(sequence) => &sequence.name,
            None => &self.path,
        }
    }

    /// Its export on `side`, if it's there.
    pub fn export(&self, side: Side) -> Option<usize> {
        match side {
            Side::Ours => self.ours,
            Side::Theirs => self.theirs,
        }
    }

    /// What `side` did to it.
    pub fn change(&self, side: Side) -> Change {
        match side {
            Side::Ours => self.ours_change,
            Side::Theirs => self.theirs_change,
        }
    }
}

/// What identifies an object in any version: its class's path and its path,
/// lowercase (as `pkg diff` matches them).
type Key = (String, String);

fn class_path(package: &Package, export: usize) -> String {
    match package.exports()[export].class {
        ObjectRef::Null => "Core.Class".to_string(),
        class => package.full_path(class).unwrap_or_default(),
    }
}

fn path(package: &Package, export: usize) -> String {
    package.path(ObjectRef::Export(export)).unwrap_or_default()
}

fn key(package: &Package, export: usize) -> Key {
    (
        class_path(package, export).to_lowercase(),
        path(package, export).to_lowercase(),
    )
}

/// Every export of a package by its key.
fn keys(package: &Package) -> HashMap<Key, usize> {
    (0..package.exports().len())
        .map(|i| (key(package, i), i))
        .collect()
}

/// A diff's exports that really differ (not only in what changes each time a
/// package is saved).
fn changed(diff: Vec<ExportDiff>) -> impl Iterator<Item = ExportDiff> {
    diff.into_iter().filter(|e| e.has_changes(false))
}

/// What an export diff says of the object other than its properties.
fn other(diff: &ExportDiff) -> bool {
    diff.size.is_some()
        || diff.flags.is_some()
        || diff.super_struct.is_some()
        || diff.native.is_some()
        || !diff.declaration.is_empty()
        || diff.code.is_some()
}

fn non_volatile(properties: Vec<PropertyDiff>) -> Vec<PropertyDiff> {
    properties
        .into_iter()
        .filter(|p| !p.is_volatile())
        .collect()
}

/// The objects each export of a version refers to, by object id, and where
/// they couldn't be read.
pub(crate) struct References {
    /// For each export, the ids of the objects it needs: its outer, its
    /// class if that's an export, and what its data refers to (but a level's
    /// actors, which the merge works out again).
    pub(crate) of: Vec<Vec<u32>>,
}

/// A three-way (or two-way) comparison of a package's versions.
pub struct Merge {
    /// The package's name.
    pub name: String,
    pub base: Option<Version>,
    pub ours: Version,
    pub theirs: Version,
    /// The objects that differ, sorted by group, then class, then path.
    pub objects: Vec<Object>,
    /// The groups' names, in the order of the rules that made them.
    pub groups: Vec<String>,
    /// The choice each group starts with, if its rule gives one.
    pub group_choices: Vec<Option<crate::Choice>>,
    /// Whether it's a map: either side has a level.
    pub is_map: bool,
    /// The animation sets split into their sequences.
    pub animations: Vec<Animation>,
    /// Every object in ours or theirs, by id: its index in `objects` if it
    /// differs.
    pub(crate) ids: Ids,
    pub(crate) references: [References; 2],
}

/// Object ids: every key of ours and theirs, numbered.
pub(crate) struct Ids {
    /// Each export's id, for ours and theirs.
    pub(crate) of: [Vec<u32>; 2],
    /// For each id, its object in [`Merge::objects`] if it differs.
    pub(crate) object: Vec<Option<usize>>,
    /// For each id, whether ours has it.
    pub(crate) in_ours: Vec<bool>,
    /// For each id, its export in ours and in theirs.
    pub(crate) export: [Vec<Option<usize>>; 2],
}

impl Merge {
    /// Compares the versions and sorts what differs into groups by `rules`.
    /// With no base, every difference between ours and theirs is a
    /// conflict.
    pub fn new(base: Option<Version>, ours: Version, theirs: Version, rules: &Rules) -> Merge {
        let mut objects = match &base {
            Some(base) => three_way(base, &ours, &theirs),
            None => two_way(&ours, &theirs),
        };
        let mut animations = crate::animation::split(base.as_ref(), &ours, &theirs, &mut objects);
        let is_map = [&ours, &theirs].iter().any(|v| level(&v.package).is_some());
        // Groups, by rules: in the rules' order, then by name.
        let mut found: Vec<(usize, String, Option<crate::Choice>)> = Vec::new();
        let mut of = Vec::with_capacity(objects.len());
        for object in &objects {
            let (version, export) =
                match (&object.sequence, object.ours, object.theirs, object.base) {
                    (Some(s), ..) => (&ours, animations[s.animation].exports[0]),
                    (None, Some(e), _, _) => (&ours, e),
                    (None, _, Some(e), _) => (&theirs, e),
                    (None, _, _, Some(e)) => (base.as_ref().expect("a base"), e),
                    _ => unreachable!("an object is in some version"),
                };
            let mut chain = || class_chain(version, export);
            let mut facts = Facts {
                map: is_map,
                class: &object.class,
                path: &object.path,
                chain: &mut chain,
            };
            let group = rules.group(&mut facts);
            of.push((group.0, group.1.clone()));
            if !found.iter().any(|(i, n, _)| (*i, n) == (group.0, &group.1)) {
                found.push(group);
            }
        }
        found.sort_by_key(|a| (a.0, a.1.to_lowercase()));
        for (object, (rule, name)) in objects.iter_mut().zip(of) {
            object.group = found
                .iter()
                .position(|(i, n, _)| *i == rule && *n == name)
                .expect("found above");
        }
        let names: Vec<String> = found.iter().map(|(_, n, _)| n.clone()).collect();
        let group_choices: Vec<Option<crate::Choice>> = found.iter().map(|(_, _, c)| *c).collect();
        // By group (in the rules' order of first use), class, then path.
        objects.sort_by(|a, b| {
            (a.group, a.class.to_lowercase())
                .cmp(&(b.group, b.class.to_lowercase()))
                .then_with(|| natural(&a.path, &b.path))
        });
        for (i, object) in objects.iter().enumerate() {
            if let Some(sequence) = &object.sequence {
                let animation = &mut animations[sequence.animation];
                for (s, at) in [object.ours, object.theirs].into_iter().enumerate() {
                    if let Some(at) = at {
                        animation.objects[s][at] = Some(i);
                    }
                }
            }
        }
        let ids = ids(&ours, &theirs, &objects);
        let split =
            |s: usize| -> HashSet<usize> { animations.iter().map(|a| a.exports[s]).collect() };
        let references = [
            references(&ours, &ids.of[0], &split(0)),
            references(&theirs, &ids.of[1], &split(1)),
        ];
        Merge {
            name: ours.package.name.clone(),
            base,
            ours,
            theirs,
            objects,
            groups: names,
            group_choices,
            is_map,
            animations,
            ids,
            references,
        }
    }

    /// The version of `side`.
    pub fn version(&self, side: Side) -> &Version {
        match side {
            Side::Ours => &self.ours,
            Side::Theirs => &self.theirs,
        }
    }

    /// Whether there's no base: every difference is a choice.
    pub fn two_way(&self) -> bool {
        self.base.is_none()
    }

    /// The objects in group `group`, by index into [`Merge::objects`].
    pub fn in_group(&self, group: usize) -> impl Iterator<Item = usize> + '_ {
        self.objects
            .iter()
            .enumerate()
            .filter(move |(_, o)| o.group == group)
            .map(|(i, _)| i)
    }
}

/// `a` and `b` in natural order: ignoring case, with runs of digits
/// compared as numbers (`Light9` before `Light10`).
pub fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(c) = chars.peek().copied().filter(char::is_ascii_digit) {
                        digits.push(c);
                        chars.next();
                    }
                    digits
                };
                let (x, y) = (number(&mut a), number(&mut b));
                let (tx, ty) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                let order = tx
                    .len()
                    .cmp(&ty.len())
                    .then_with(|| tx.cmp(ty))
                    .then_with(|| x.len().cmp(&y.len()));
                if order.is_ne() {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order.is_ne() {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// The level of a package, if it has one: its export, read.
pub(crate) fn level(package: &Package) -> Option<(usize, Level)> {
    let export = (0..package.exports().len()).find(|&i| {
        package
            .full_path(package.exports()[i].class)
            .is_some_and(|c| c.eq_ignore_ascii_case("Engine.Level"))
    })?;
    // Its native data starts after its tags, which end with `None`.
    let start = package.properties(export).ok().and_then(|mut p| {
        for property in p.by_ref() {
            property.ok()?;
        }
        Some(p.offset())
    })?;
    let (level, _) = package.read_native::<Level>(export, start).ok()?;
    Some((export, level))
}

/// The class of `export` and its superclasses, nearest first.
fn class_chain(version: &Version, export: usize) -> Vec<String> {
    let package = &version.package;
    let mut chain = vec![class_path(package, export)];
    let mut class = match version.packages.class_of(package, export) {
        Some(StructRef::Script(scope)) => Some(scope),
        _ => None,
    };
    while let Some(scope) = class {
        let path = scope
            .package
            .full_path(ObjectRef::Export(scope.export))
            .unwrap_or_default();
        if !chain.contains(&path) {
            chain.push(path);
        }
        class = version.packages.superclass(&scope).flatten();
    }
    chain
}

fn object(package: &Package, export: usize) -> Object {
    Object {
        class: class_path(package, export),
        path: path(package, export),
        base: None,
        ours: None,
        theirs: None,
        ours_change: Change::Unchanged,
        theirs_change: Change::Unchanged,
        auto: Auto::Conflict,
        group: 0,
        ours_properties: Vec::new(),
        theirs_properties: Vec::new(),
        ours_other: false,
        theirs_other: false,
        sequence: None,
    }
}

fn three_way(base: &Version, ours: &Version, theirs: &Version) -> Vec<Object> {
    let (ours_keys, theirs_keys) = (keys(&ours.package), keys(&theirs.package));
    let mut by_key: HashMap<Key, Object> = HashMap::new();
    for (side, version) in [(Side::Ours, ours), (Side::Theirs, theirs)] {
        let diff = diff(&base.side(), &version.side());
        for export in changed(diff.exports) {
            let (package, index) = match export.old {
                Some(i) => (&base.package, i),
                None => (&version.package, export.new.expect("added")),
            };
            let key = key(package, index);
            let entry = by_key.entry(key).or_insert_with(|| object(package, index));
            entry.base = export.old;
            let change = match (export.old, export.new) {
                (None, _) => Change::Added,
                (_, None) => Change::Removed,
                _ => Change::Changed,
            };
            let properties = non_volatile(export.properties.clone());
            let other = other(&export);
            match side {
                Side::Ours => {
                    entry.ours_change = change;
                    entry.ours_properties = properties;
                    entry.ours_other = other;
                }
                Side::Theirs => {
                    entry.theirs_change = change;
                    entry.theirs_properties = properties;
                    entry.theirs_other = other;
                }
            }
        }
    }
    // Where each object is on each side, and what to do with it.
    let mut both = Vec::new();
    for (key, object) in &mut by_key {
        object.ours = ours_keys.get(key).copied();
        object.theirs = theirs_keys.get(key).copied();
        object.auto = match (object.ours_change, object.theirs_change) {
            (_, Change::Unchanged) => Auto::Ours,
            (Change::Unchanged, _) => Auto::Theirs,
            (Change::Removed, Change::Removed) => Auto::Same,
            (Change::Removed, _) | (_, Change::Removed) => Auto::Conflict,
            _ => {
                both.push(key.clone());
                Auto::Same
            }
        };
    }
    // Changed on both sides: the same if ours and theirs don't differ.
    if !both.is_empty() {
        let ours_exports: Vec<usize> = both
            .iter()
            .map(|k| by_key[k].ours.expect("there"))
            .collect();
        let theirs_exports: Vec<usize> = both
            .iter()
            .map(|k| by_key[k].theirs.expect("there"))
            .collect();
        let diff = diff(
            &DiffSide {
                exports: Some(&ours_exports),
                ..ours.side()
            },
            &DiffSide {
                exports: Some(&theirs_exports),
                ..theirs.side()
            },
        );
        for export in changed(diff.exports) {
            let index = export.old.or(export.new).expect("in one");
            let package = if export.old.is_some() {
                &ours.package
            } else {
                &theirs.package
            };
            if let Some(object) = by_key.get_mut(&key(package, index)) {
                object.auto = Auto::Conflict;
            }
        }
    }
    by_key.into_values().collect()
}

fn two_way(ours: &Version, theirs: &Version) -> Vec<Object> {
    let diff = diff(&ours.side(), &theirs.side());
    changed(diff.exports)
        .map(|export| {
            let (package, index) = match export.old {
                Some(i) => (&ours.package, i),
                None => (&theirs.package, export.new.expect("in one")),
            };
            let mut object = object(package, index);
            object.ours = export.old;
            object.theirs = export.new;
            (object.ours_change, object.theirs_change) = match (export.old, export.new) {
                (Some(_), None) => (Change::Added, Change::Unchanged),
                (None, Some(_)) => (Change::Unchanged, Change::Added),
                _ => (Change::Changed, Change::Changed),
            };
            object.ours_other = other(&export);
            object.ours_properties = non_volatile(export.properties);
            object
        })
        .collect()
}

fn ids(ours: &Version, theirs: &Version, objects: &[Object]) -> Ids {
    let mut by_key: HashMap<Key, u32> = HashMap::new();
    let mut in_ours = Vec::new();
    let mut of = [Vec::new(), Vec::new()];
    for (s, version) in [ours, theirs].into_iter().enumerate() {
        let package = &version.package;
        for i in 0..package.exports().len() {
            let next = by_key.len() as u32;
            let id = *by_key.entry(key(package, i)).or_insert(next);
            if id as usize == in_ours.len() {
                in_ours.push(s == 0);
            }
            of[s].push(id);
        }
    }
    let mut export = [vec![None; by_key.len()], vec![None; by_key.len()]];
    for (s, of) in of.iter().enumerate() {
        for (i, id) in of.iter().enumerate() {
            export[s][*id as usize] = Some(i);
        }
    }
    let mut object = vec![None; by_key.len()];
    for (index, o) in objects
        .iter()
        .enumerate()
        .filter(|(_, o)| o.sequence.is_none())
    {
        let package = match (o.ours, o.theirs) {
            (Some(i), _) => Some((&ours.package, i)),
            (_, Some(i)) => Some((&theirs.package, i)),
            // Removed on both sides: in neither.
            _ => None,
        };
        if let Some((package, i)) = package
            && let Some(&id) = by_key.get(&key(package, i))
        {
            object[id as usize] = Some(index);
        }
    }
    Ids {
        of,
        object,
        in_ours,
        export,
    }
}

/// `split`: the animation sets split into their sequences, which refer only
/// to their outer and class here (their sequences' objects are theirs).
fn references(version: &Version, ids: &[u32], split: &HashSet<usize>) -> References {
    let package = &version.package;
    let actors: HashSet<usize> = level(package)
        .map(|(_, level)| {
            level
                .actors
                .iter()
                .filter_map(|a| match a {
                    ObjectRef::Export(i) => Some(*i),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let level = self::level(package).map(|(export, _)| export);
    let of = (0..package.exports().len())
        .map(|i| {
            let export = &package.exports()[i];
            let mut objects = vec![export.outer, export.class];
            if !split.contains(&i) {
                objects.extend(version.packages.references(package, i).unwrap_or_default());
            }
            let mut seen = HashSet::new();
            objects
                .into_iter()
                .filter_map(|object| match object {
                    ObjectRef::Export(j) if !(Some(i) == level && actors.contains(&j)) => {
                        Some(ids[j])
                    }
                    _ => None,
                })
                .filter(|id| seen.insert(*id))
                .collect()
        })
        .collect();
    References { of }
}
