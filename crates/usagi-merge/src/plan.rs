//! The plan file: the choices made for a merge, saved as they're made so
//! that a merge can be stopped and picked up again, or applied without the
//! view.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::choices::{Choice, Choices};
use crate::model::Merge;

/// What's saved of a merge.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Plan {
    /// The package's path in the repository, as git names it.
    pub path: String,
    /// The versions the choices were made for, by their git object ids
    /// (empty if not known): choices for other versions aren't loaded.
    #[serde(default)]
    pub versions: Versions,
    #[serde(default)]
    pub package: Choice,
    /// By group name.
    #[serde(default)]
    pub groups: BTreeMap<String, Choice>,
    /// By object, as `Class'Path'`.
    #[serde(default)]
    pub objects: BTreeMap<String, Choice>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Versions {
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub ours: String,
    #[serde(default)]
    pub theirs: String,
}

impl Plan {
    /// The plan of `choices`.
    pub fn of(path: &str, versions: Versions, merge: &Merge, choices: &Choices) -> Plan {
        Plan {
            path: path.to_string(),
            versions,
            package: choices.package,
            groups: merge
                .groups
                .iter()
                .zip(&choices.groups)
                .filter_map(|(name, choice)| choice.map(|c| (name.clone(), c)))
                .collect(),
            objects: merge
                .objects
                .iter()
                .zip(&choices.objects)
                .filter_map(|(object, choice)| choice.map(|c| (object.reference(), c)))
                .collect(),
        }
    }

    /// The choices of the plan, for `merge`. Groups and objects it names
    /// that `merge` doesn't have are left out.
    pub fn choices(&self, merge: &Merge) -> Choices {
        let mut choices = Choices::new(merge);
        choices.package = self.package;
        for (i, name) in merge.groups.iter().enumerate() {
            if let Some(choice) = self.groups.get(name) {
                choices.groups[i] = Some(*choice);
            }
        }
        let objects: BTreeMap<String, Choice> = self
            .objects
            .iter()
            .map(|(k, v)| (k.to_lowercase(), *v))
            .collect();
        for (i, object) in merge.objects.iter().enumerate() {
            choices.objects[i] = objects.get(&object.reference().to_lowercase()).copied();
        }
        choices
    }

    /// Reads a plan file.
    ///
    /// # Errors
    ///
    /// It can't be read, or isn't a plan.
    pub fn read(path: &Path) -> Result<Plan, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Writes the plan file, making its folder if need be.
    ///
    /// # Errors
    ///
    /// It can't be written.
    pub fn write(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let text = serde_json::to_string_pretty(self).expect("a plan is JSON");
        std::fs::write(path, text + "\n").map_err(|e| format!("{}: {e}", path.display()))
    }
}
