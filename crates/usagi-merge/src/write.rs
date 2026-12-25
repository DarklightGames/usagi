//! Writing the merged package: ours, with theirs' choices applied.

use usagi_pkg::{PackageEditor, PackageFlags, Pick, Sequence};

use crate::choices::{Choices, Resolved};
use crate::model::{Merge, Side};

/// What the merged package is made of.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Summary {
    /// Objects that differ, taken from each side (including those left out
    /// because the side chosen doesn't have them), but those both sides
    /// changed the same way.
    pub from_ours: usize,
    pub from_theirs: usize,
    /// Objects both sides changed the same way, left on Auto.
    pub same: usize,
    /// Objects that differ and are left out: deleted by the side chosen, or
    /// added by the other.
    pub left_out: Vec<String>,
    /// Whether every object is from one side, so the package is that
    /// side's file (with [`Flags::written`] as its flags).
    pub whole: Option<Side>,
    pub flags: Flags,
}

/// The package's flags (`ServerSideOnly`, `AllowDownload`, ...), which
/// aren't an object: merged flag by flag, each taken from the side that
/// changed it (both can't change one flag differently). Without a base, the
/// package's choice's (ours on Auto).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Flags {
    pub ours: PackageFlags,
    pub theirs: PackageFlags,
    pub written: PackageFlags,
}

impl Flags {
    fn of(merge: &Merge, choices: &Choices) -> Flags {
        let flags = |side: Side| merge.version(side).package.summary.package_flags;
        let (ours, theirs) = (flags(Side::Ours), flags(Side::Theirs));
        let written = match &merge.base {
            Some(base) => {
                let base = base.package.summary.package_flags.0;
                // Ours where ours changed it, otherwise theirs.
                PackageFlags(ours.0 ^ ((theirs.0 ^ base) & !(ours.0 ^ base)))
            }
            None if choices.package == crate::Choice::Theirs => theirs,
            None => ours,
        };
        Flags {
            ours,
            theirs,
            written,
        }
    }

    /// The flags' names, as `pkg flags` shows them.
    pub fn describe(flags: PackageFlags) -> String {
        let names = flags.names();
        if names.is_empty() {
            "none".into()
        } else {
            names.join(", ")
        }
    }

    /// What to say about them, if the sides differ.
    pub fn note(&self) -> Option<String> {
        (self.ours != self.theirs).then(|| {
            format!(
                "package flags {} (ours {}, theirs {})",
                Flags::describe(self.written),
                Flags::describe(self.ours),
                Flags::describe(self.theirs)
            )
        })
    }
}

/// Why a merge can't be written yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unwritten {
    /// Conflicts still on Auto, by reference.
    Open(Vec<String>),
    /// References to objects left out: `(referrer, referred)`.
    Broken(Vec<(String, String)>),
    /// The package writer refused it.
    Refused(String),
}

impl std::fmt::Display for Unwritten {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unwritten::Open(open) => write!(
                f,
                "{} conflict{} still open: {}",
                open.len(),
                if open.len() == 1 { " is" } else { "s are" },
                list(open)
            ),
            Unwritten::Broken(broken) => {
                let pairs: Vec<String> = broken
                    .iter()
                    .map(|(from, to)| format!("{from} refers to {to}, which is left out"))
                    .collect();
                write!(f, "{}", list(&pairs))
            }
            Unwritten::Refused(why) => write!(f, "the package can't be written: {why}"),
        }
    }
}

fn list(items: &[String]) -> String {
    const SHOWN: usize = 10;
    let mut text = items
        .iter()
        .take(SHOWN)
        .cloned()
        .collect::<Vec<_>>()
        .join("; ");
    if items.len() > SHOWN {
        text.push_str(&format!("; and {} more", items.len() - SHOWN));
    }
    text
}

/// What the merged package takes from each side.
pub fn summary(merge: &Merge, choices: &Choices) -> Summary {
    let mut summary = Summary {
        flags: Flags::of(merge, choices),
        ..Summary::default()
    };
    let (mut all_ours, mut all_theirs) = (true, true);
    for (i, object) in merge.objects.iter().enumerate() {
        let side = match choices.resolved(merge, i) {
            Resolved::Side(side) => side,
            Resolved::Open => {
                (all_ours, all_theirs) = (false, false);
                continue;
            }
        };
        let same = object.auto == crate::model::Auto::Same;
        if same && choices.effective(merge, i) == crate::Choice::Auto {
            summary.same += 1;
            continue;
        }
        match side {
            Side::Ours => {
                summary.from_ours += 1;
                all_theirs &= same;
            }
            Side::Theirs => {
                summary.from_theirs += 1;
                all_ours &= same;
            }
        }
        if object.export(side).is_none() && (object.ours.is_some() || object.theirs.is_some()) {
            summary.left_out.push(object.reference());
        }
    }
    summary.whole = if all_ours {
        Some(Side::Ours)
    } else if all_theirs {
        Some(Side::Theirs)
    } else {
        None
    };
    summary
}

/// The merged package's bytes.
///
/// # Errors
///
/// A conflict is still open, a reference would break, or the package
/// writer refuses an object.
pub fn write(merge: &Merge, choices: &Choices) -> Result<Vec<u8>, Unwritten> {
    let open: Vec<String> = choices
        .open(merge)
        .map(|i| merge.objects[i].reference())
        .collect();
    if !open.is_empty() {
        return Err(Unwritten::Open(open));
    }
    let broken = choices.broken(merge);
    if !broken.is_empty() {
        return Err(Unwritten::Broken(
            broken
                .into_iter()
                .map(|b| (b.from_reference, b.to_reference))
                .collect(),
        ));
    }
    let summary = summary(merge, choices);
    let flags = summary.flags.written;
    // One side's file, as it is but its flags.
    if let Some(side) = summary.whole {
        let mut bytes = merge.version(side).bytes.as_ref().clone();
        if merge.version(side).package.summary.package_flags != flags {
            usagi_pkg::set_package_flags_in(&mut bytes, flags)
                .map_err(|e| Unwritten::Refused(e.to_string()))?;
        }
        return Ok(bytes);
    }
    let picks = picks(merge, choices);
    let mut editor = PackageEditor::compose(&merge.ours.package, &picks)
        .map_err(|e| Unwritten::Refused(e.to_string()))?;
    editor.summary.package_flags = flags;
    // Each pick's classes are found by its own side's packages; ours' find
    // the classes of the result's imports, as the result is ours' package.
    editor
        .to_bytes(&merge.ours.packages)
        .map_err(|e| Unwritten::Refused(e.to_string()))
}

/// The objects of the merged package: ours' in their order, each from the
/// side chosen (left out if that side doesn't have it), then those only
/// theirs has, in theirs' order.
fn picks<'a>(merge: &'a Merge, choices: &Choices) -> Vec<Pick<'a>> {
    let pick = |side: Side, export: usize| {
        let version = merge.version(side);
        Pick::new(&version.packages, &version.package, export)
    };
    let side_of = |id: u32| -> Option<(Side, usize)> {
        match merge.ids.object[id as usize] {
            None => None,
            Some(object) => match choices.resolved(merge, object) {
                Resolved::Side(side) => Some((side, object)),
                Resolved::Open => unreachable!("nothing is open when it's written"),
            },
        }
    };
    let mut picks = Vec::new();
    for (export, &id) in merge.ids.of[0].iter().enumerate() {
        match side_of(id) {
            None => {
                let mut pick = pick(Side::Ours, export);
                if let Some(animation) = merge.animations.iter().find(|a| a.exports[0] == export) {
                    pick.sequences = Some(sequences(merge, choices, animation));
                }
                picks.push(pick);
            }
            Some((side, object)) => {
                if let Some(e) = merge.objects[object].export(side) {
                    picks.push(pick(side, e));
                }
            }
        }
    }
    for (export, &id) in merge.ids.of[1].iter().enumerate() {
        if merge.ids.in_ours[id as usize] {
            continue;
        }
        if let Some((Side::Theirs, _)) = side_of(id) {
            picks.push(pick(Side::Theirs, export));
        }
    }
    picks
}

/// The sequences of a split animation set, as chosen: ours' in their order
/// (each from the side chosen, left out if that side doesn't have it), then
/// those only theirs has, in theirs' order.
fn sequences<'a>(
    merge: &'a Merge,
    choices: &Choices,
    animation: &crate::animation::Animation,
) -> Vec<Sequence<'a>> {
    let sequence = |side: Side, index: usize| {
        let version = merge.version(side);
        let s = match side {
            Side::Ours => 0,
            Side::Theirs => 1,
        };
        Sequence {
            packages: &version.packages,
            package: &version.package,
            export: animation.exports[s],
            index,
        }
    };
    let side = |object: usize| match choices.resolved(merge, object) {
        Resolved::Side(side) => side,
        Resolved::Open => unreachable!("nothing is open when it's written"),
    };
    let mut sequences = Vec::new();
    for (index, object) in animation.objects[0].iter().enumerate() {
        match object {
            None => sequences.push(sequence(Side::Ours, index)),
            Some(o) => {
                let side = side(*o);
                if let Some(at) = merge.objects[*o].export(side) {
                    sequences.push(sequence(side, at));
                }
            }
        }
    }
    for (index, object) in animation.objects[1].iter().enumerate() {
        if let Some(o) = object
            && merge.objects[*o].ours.is_none()
            && side(*o) == Side::Theirs
        {
            sequences.push(sequence(Side::Theirs, index));
        }
    }
    sequences
}
