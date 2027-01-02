//! Groups: how the objects that differ are sorted, so that each group can
//! be taken from one side at once.
//!
//! The groups are rules read from a TOML file ([`DEFAULT_RULES`] unless the
//! repository or the command line gives another), so they can be changed
//! without changing usagi-merge. The first rule whose conditions all hold
//! names an object's group.

use std::path::Path;

use globset::{GlobSet, GlobSetBuilder};
use serde::Deserialize;

use crate::choices::Choice;

/// The rules usagi-merge uses unless it's given others.
pub const DEFAULT_RULES: &str = include_str!("groups.toml");

/// The group of an object no rule matches.
pub const OTHER: &str = "Other";

/// What stands for the project's own packages in `class-package`.
const PROJECT: &str = "@project";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RulesFile {
    #[serde(default, rename = "group")]
    groups: Vec<RuleSpec>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct RuleSpec {
    name: String,
    choice: Option<Choice>,
    map: Option<bool>,
    #[serde(default)]
    class: Vec<String>,
    #[serde(default)]
    class_package: Vec<String>,
    #[serde(default)]
    subclass_of: Vec<String>,
    #[serde(default)]
    path: Vec<String>,
}

/// One rule: a group's name, and when an object is in it.
#[derive(Debug)]
struct Rule {
    name: String,
    choice: Option<Choice>,
    map: Option<bool>,
    class: Option<GlobSet>,
    class_package: Option<GlobSet>,
    subclass_of: Option<GlobSet>,
    path: Option<GlobSet>,
}

/// The rules that sort objects into groups.
#[derive(Debug)]
pub struct Rules {
    rules: Vec<Rule>,
}

/// What a rule looks at of an object.
pub struct Facts<'a> {
    /// Whether the package is a map (it has a level).
    pub map: bool,
    /// The object's class, with its package: `Engine.Light`.
    pub class: &'a str,
    /// The object's path in its package, without the package's name.
    pub path: &'a str,
    /// The object's class and its superclasses, nearest first, each with
    /// its package; asked for only if a rule has `subclass-of`.
    pub chain: &'a mut dyn FnMut() -> Vec<String>,
}

fn globs(patterns: &[String], what: &str) -> Result<Option<GlobSet>, String> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        let glob = globset::GlobBuilder::new(pattern)
            .case_insensitive(true)
            .literal_separator(false)
            .build()
            .map_err(|e| format!("{what} {pattern:?}: {e}"))?;
        builder.add(glob);
    }
    builder
        .build()
        .map(Some)
        .map_err(|e| format!("{what}: {e}"))
}

impl Rules {
    /// The rules in `text` (TOML, as [`DEFAULT_RULES`]), with `@project`
    /// standing for the globs `project`.
    ///
    /// # Errors
    ///
    /// The text isn't TOML of rules, or a glob is malformed.
    pub fn parse(text: &str, project: &[String]) -> Result<Rules, String> {
        let file: RulesFile = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut rules = Vec::new();
        for spec in file.groups {
            let class_package: Vec<String> = spec
                .class_package
                .iter()
                .flat_map(|p| {
                    if p == PROJECT {
                        project.to_vec()
                    } else {
                        vec![p.clone()]
                    }
                })
                .collect();
            // `@project` with no project matches nothing.
            let none = !spec.class_package.is_empty() && class_package.is_empty();
            let class_package = if none {
                Some(GlobSet::empty())
            } else {
                globs(&class_package, "class-package")?
            };
            rules.push(Rule {
                name: spec.name,
                choice: spec.choice,
                map: spec.map,
                class: globs(&spec.class, "class")?,
                class_package,
                subclass_of: globs(&spec.subclass_of, "subclass-of")?,
                path: globs(&spec.path, "path")?,
            });
        }
        Ok(Rules { rules })
    }

    /// The default rules, with `@project` standing for `project`.
    pub fn default_with(project: &[String]) -> Rules {
        Rules::parse(DEFAULT_RULES, project).expect("the default rules parse")
    }

    /// The group of an object: the index of the rule that matched (the
    /// number of rules for none), its name, and the choice the group starts
    /// with, if its rule gives one.
    pub fn group(&self, facts: &mut Facts) -> (usize, String, Option<Choice>) {
        let (class_package, class_name) = facts.class.split_once('.').unwrap_or(("", facts.class));
        let mut chain: Option<Vec<String>> = None;
        for (index, rule) in self.rules.iter().enumerate() {
            if rule.map.is_some_and(|map| map != facts.map) {
                continue;
            }
            if rule
                .class
                .as_ref()
                .is_some_and(|g| !g.is_match(facts.class))
            {
                continue;
            }
            if rule
                .class_package
                .as_ref()
                .is_some_and(|g| !g.is_match(class_package))
            {
                continue;
            }
            if rule.path.as_ref().is_some_and(|g| !g.is_match(facts.path)) {
                continue;
            }
            if let Some(globs) = &rule.subclass_of {
                let chain = chain.get_or_insert_with(|| (facts.chain)());
                if !chain.iter().any(|class| globs.is_match(class)) {
                    continue;
                }
            }
            let group = match facts.path.split_once('.') {
                Some((group, _)) => group,
                None => "(top)",
            };
            let name = rule
                .name
                .replace("{group}", group)
                .replace("{class-name}", class_name)
                .replace("{class-package}", class_package)
                .replace("{class}", facts.class);
            return (index, name, rule.choice);
        }
        (self.rules.len(), OTHER.to_string(), None)
    }
}

/// The project's own packages for `@project`: the `include` globs of the
/// nearest `usagi.toml` (or `.usagi.toml`) at or above `dir` that has them.
pub fn project_packages(dir: &Path) -> Vec<String> {
    #[derive(Deserialize)]
    struct Include {
        include: Option<Vec<String>>,
    }
    for dir in dir.ancestors() {
        for name in ["usagi.toml", ".usagi.toml"] {
            let Ok(text) = std::fs::read_to_string(dir.join(name)) else {
                continue;
            };
            if let Ok(Include {
                include: Some(include),
            }) = toml::from_str::<Include>(&text)
            {
                return include;
            }
        }
    }
    Vec::new()
}
