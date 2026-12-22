//! Choices: which side each object is taken from. They stack: one for the
//! whole package, one per group, one per object, and the most specific one
//! set wins.

use serde::{Deserialize, Serialize};

use crate::model::{Auto, Merge, Side};

/// A choice, at any level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    /// Whichever side changed it; a conflict if both did, differently.
    #[default]
    Auto,
    Ours,
    Theirs,
}

impl Choice {
    pub fn of(side: Side) -> Choice {
        match side {
            Side::Ours => Choice::Ours,
            Side::Theirs => Choice::Theirs,
        }
    }
}

/// Every choice made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choices {
    pub package: Choice,
    /// By group; `None` takes the package's.
    pub groups: Vec<Option<Choice>>,
    /// By object; `None` takes its group's.
    pub objects: Vec<Option<Choice>>,
}

/// Where an object in the merged package comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolved {
    /// From this side (which may not have it: then it's left out).
    Side(Side),
    /// Not decided: a conflict left on Auto.
    Open,
}

impl Choices {
    /// Everything on Auto, but the groups whose rules start them on a side.
    pub fn new(merge: &Merge) -> Choices {
        Choices {
            package: Choice::Auto,
            groups: merge.group_choices.clone(),
            objects: vec![None; merge.objects.len()],
        }
    }

    /// The choice that applies to object `object`.
    pub fn effective(&self, merge: &Merge, object: usize) -> Choice {
        self.objects[object]
            .or(self.groups[merge.objects[object].group])
            .unwrap_or(self.package)
    }

    /// The choice that applies to group `group`.
    pub fn group(&self, group: usize) -> Choice {
        self.groups[group].unwrap_or(self.package)
    }

    /// Where object `object` comes from.
    pub fn resolved(&self, merge: &Merge, object: usize) -> Resolved {
        match self.effective(merge, object) {
            Choice::Ours => Resolved::Side(Side::Ours),
            Choice::Theirs => Resolved::Side(Side::Theirs),
            Choice::Auto => match merge.objects[object].auto {
                Auto::Ours | Auto::Same => Resolved::Side(Side::Ours),
                Auto::Theirs => Resolved::Side(Side::Theirs),
                Auto::Conflict => Resolved::Open,
            },
        }
    }

    /// The objects still open: conflicts left on Auto.
    pub fn open<'a>(&'a self, merge: &'a Merge) -> impl Iterator<Item = usize> + 'a {
        (0..merge.objects.len()).filter(move |&i| self.resolved(merge, i) == Resolved::Open)
    }

    /// Whether every object is decided and nothing refers to an object
    /// that's left out.
    pub fn is_complete(&self, merge: &Merge) -> bool {
        self.open(merge).next().is_none() && self.broken(merge).is_empty()
    }

    /// The side the merged package's object of id `id` comes from, if it's
    /// in it.
    fn source(&self, merge: &Merge, id: u32) -> Option<Side> {
        match merge.ids.object[id as usize] {
            None => merge.ids.in_ours[id as usize].then_some(Side::Ours),
            Some(object) => {
                let side = match self.resolved(merge, object) {
                    Resolved::Side(side) => side,
                    // Not decided: as it is in ours, for now.
                    Resolved::Open => Side::Ours,
                };
                merge.objects[object].export(side).map(|_| side)
            }
        }
    }

    /// The references that would break: an object kept (by index into
    /// [`Merge::objects`] if it differs, `None` if not) and the object it
    /// refers to that's left out, as `(referrer, referred)` references.
    pub fn broken(&self, merge: &Merge) -> Vec<Broken> {
        let mut broken = Vec::new();
        let ids = merge.ids.object.len() as u32;
        let sources: Vec<Option<Side>> = (0..ids).map(|id| self.source(merge, id)).collect();
        for (s, side) in [Side::Ours, Side::Theirs].into_iter().enumerate() {
            let package = &merge.version(side).package;
            for (export, refs) in merge.references[s].of.iter().enumerate() {
                let id = merge.ids.of[s][export];
                if sources[id as usize] != Some(side) {
                    continue;
                }
                for &to in refs {
                    if sources[to as usize].is_none() {
                        let target =
                            merge.ids.export[s][to as usize].expect("an export of the package");
                        broken.push(Broken {
                            from: merge.ids.object[id as usize],
                            from_reference: package.reference(usagi_pkg::ObjectRef::Export(export)),
                            to: merge.ids.object[to as usize],
                            to_reference: package.reference(usagi_pkg::ObjectRef::Export(target)),
                        });
                    }
                }
            }
        }
        // Sequences of split animation sets: what their notifies refer to.
        // The set itself is ours', with ours' sequences that don't differ.
        for (s, side) in [Side::Ours, Side::Theirs].into_iter().enumerate() {
            let package = &merge.version(side).package;
            let mut check =
                |from: Option<usize>, from_reference: &dyn Fn() -> String, export: usize| {
                    let to = merge.ids.of[s][export];
                    if sources[to as usize].is_none() {
                        broken.push(Broken {
                            from,
                            from_reference: from_reference(),
                            to: merge.ids.object[to as usize],
                            to_reference: package.reference(usagi_pkg::ObjectRef::Export(export)),
                        });
                    }
                };
            for (o, object) in merge.objects.iter().enumerate() {
                let Some(sequence) = &object.sequence else {
                    continue;
                };
                if self.resolved(merge, o) != Resolved::Side(side) || object.export(side).is_none()
                {
                    continue;
                }
                for &export in &sequence.objects[s] {
                    check(Some(o), &|| object.reference(), export);
                }
            }
            if side == Side::Ours {
                for animation in &merge.animations {
                    let reference =
                        || package.reference(usagi_pkg::ObjectRef::Export(animation.exports[0]));
                    for &export in &animation.kept {
                        check(None, &reference, export);
                    }
                }
            }
        }
        broken
    }
}

/// A reference that would break.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Broken {
    /// The object that refers, if it differs.
    pub from: Option<usize>,
    pub from_reference: String,
    /// The object it refers to, if it differs.
    pub to: Option<usize>,
    pub to_reference: String,
}

/// Choices, and the choices before each change, to undo it.
#[derive(Debug, Clone)]
pub struct History {
    pub choices: Choices,
    undo: Vec<Choices>,
}

impl History {
    pub fn new(choices: Choices) -> History {
        History {
            choices,
            undo: Vec::new(),
        }
    }

    /// Changes the choices with `change`, as one step to undo. A change that
    /// changes nothing isn't a step.
    pub fn change(&mut self, change: impl FnOnce(&mut Choices)) -> bool {
        let before = self.choices.clone();
        change(&mut self.choices);
        let changed = before != self.choices;
        if changed {
            self.undo.push(before);
        }
        changed
    }

    /// Undoes the last change; `false` if there's none.
    pub fn undo(&mut self) -> bool {
        match self.undo.pop() {
            Some(before) => {
                self.choices = before;
                true
            }
            None => false,
        }
    }
}
