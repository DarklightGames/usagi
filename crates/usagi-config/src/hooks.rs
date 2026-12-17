//! Build hooks: the commands `build.pre-build` and `build.post-build` list,
//! as `docs/CLI.md` describes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::de::value::{MapAccessDeserializer, SeqAccessDeserializer};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

/// One entry of `build.pre-build` or `build.post-build`: a string, run
/// through the platform's shell; an array, an argument vector run without a
/// shell; or a table that adds a working directory, environment variables and
/// commands for particular systems.
#[derive(Debug, Clone, PartialEq)]
pub enum Hook {
    Command(HookCommand),
    Table(HookTable),
}

/// What a hook runs.
#[derive(Debug, Clone, PartialEq)]
pub enum HookCommand {
    /// A command line for the platform's shell: `sh -c` on Unix, `cmd /D /S
    /// /C` on Windows.
    Shell(String),
    /// A program and its arguments, run without a shell.
    Argv(Vec<String>),
}

/// The table form of a hook. `run` is the command for every system that
/// doesn't have its own; `windows`, `linux` and `macos` replace it for that
/// system, and `unix` for both of the latter (a system's own key wins over
/// `unix`). A system with no command skips the hook.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct HookTable {
    pub run: Option<HookCommand>,
    pub windows: Option<HookCommand>,
    pub linux: Option<HookCommand>,
    pub macos: Option<HookCommand>,
    pub unix: Option<HookCommand>,
    /// The working directory, relative to the configuration's directory.
    pub cwd: Option<PathBuf>,
    /// Environment variables, added to the ones usagi sets.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

// Written by hand rather than as untagged enums, so that a value of the wrong
// shape is reported where it is, and as what was expected.
impl<'de> Deserialize<'de> for Hook {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Hook;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a command string, an array of strings, or a table")
            }
            fn visit_str<E: de::Error>(self, line: &str) -> Result<Hook, E> {
                Ok(Hook::Command(HookCommand::Shell(line.to_string())))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Hook, A::Error> {
                Vec::deserialize(SeqAccessDeserializer::new(seq))
                    .map(|argv| Hook::Command(HookCommand::Argv(argv)))
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Hook, A::Error> {
                HookTable::deserialize(MapAccessDeserializer::new(map)).map(Hook::Table)
            }
        }
        deserializer.deserialize_any(V)
    }
}

impl<'de> Deserialize<'de> for HookCommand {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = HookCommand;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a command string or an array of strings")
            }
            fn visit_str<E: de::Error>(self, line: &str) -> Result<HookCommand, E> {
                Ok(HookCommand::Shell(line.to_string()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<HookCommand, A::Error> {
                Vec::deserialize(SeqAccessDeserializer::new(seq)).map(HookCommand::Argv)
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// A hook worked out for one system.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedHook {
    pub command: HookCommand,
    pub cwd: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
}

impl HookCommand {
    fn validate(&self) -> Result<(), String> {
        match self {
            HookCommand::Shell(line) if line.trim().is_empty() => {
                Err("a command is empty".to_string())
            }
            HookCommand::Argv(argv) if argv.first().is_none_or(|p| p.trim().is_empty()) => {
                Err("a command has no program".to_string())
            }
            _ => Ok(()),
        }
    }
}

impl Hook {
    /// Checks that every command has something to run, and that a table has
    /// at least one command.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Hook::Command(command) => command.validate(),
            Hook::Table(table) => {
                let commands = table.commands();
                if commands.is_empty() {
                    return Err(
                        "a hook table needs one of run, windows, linux, macos or unix".to_string(),
                    );
                }
                commands.into_iter().try_for_each(HookCommand::validate)
            }
        }
    }

    /// The hook for `os`, a value of [`std::env::consts::OS`]; `None` if it
    /// has no command for it.
    pub fn resolve(&self, os: &str) -> Option<ResolvedHook> {
        match self {
            Hook::Command(command) => Some(ResolvedHook {
                command: command.clone(),
                cwd: None,
                env: BTreeMap::new(),
            }),
            Hook::Table(table) => {
                let own = match os {
                    "windows" => &table.windows,
                    "linux" => &table.linux,
                    "macos" => &table.macos,
                    _ => &None,
                };
                let unix = if os == "windows" { &None } else { &table.unix };
                let command = own.as_ref().or(unix.as_ref()).or(table.run.as_ref())?;
                Some(ResolvedHook {
                    command: command.clone(),
                    cwd: table.cwd.clone(),
                    env: table.env.clone(),
                })
            }
        }
    }
}

impl HookTable {
    fn commands(&self) -> Vec<&HookCommand> {
        [
            &self.run,
            &self.windows,
            &self.linux,
            &self.macos,
            &self.unix,
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Deserialize)]
    struct Doc {
        hooks: Vec<Hook>,
    }

    fn parse(text: &str) -> Vec<Hook> {
        toml::from_str::<Doc>(text).unwrap().hooks
    }

    fn shell(line: &str) -> HookCommand {
        HookCommand::Shell(line.to_string())
    }

    #[test]
    fn forms_parse() {
        let hooks = parse(
            r#"hooks = ["echo hi", ["prog", "a"], { run = "x", cwd = "d", env = { K = "V" } }]"#,
        );
        assert_eq!(hooks[0], Hook::Command(shell("echo hi")));
        assert_eq!(
            hooks[1],
            Hook::Command(HookCommand::Argv(vec!["prog".into(), "a".into()]))
        );
        let resolved = hooks[2].resolve("linux").unwrap();
        assert_eq!(resolved.command, shell("x"));
        assert_eq!(resolved.cwd, Some(PathBuf::from("d")));
        assert_eq!(resolved.env["K"], "V");
        let plain = hooks[0].resolve("windows").unwrap();
        assert_eq!((plain.cwd, plain.env.len()), (None, 0));
    }

    #[test]
    fn unknown_key_is_an_error() {
        assert!(toml::from_str::<Doc>(r#"hooks = [{ run = "x", nope = 1 }]"#).is_err());
    }

    #[test]
    fn wrong_shapes_say_what_was_expected() {
        let message = |text: &str| toml::from_str::<Doc>(text).unwrap_err().to_string();
        let hook = message("hooks = [5]");
        assert!(hook.contains("expected a command string, an array of strings, or a table"));
        let item = message(r#"hooks = [["a", 1]]"#);
        assert!(item.contains("expected a string"), "{}", item);
        let run = message("hooks = [{ run = 3 }]");
        assert!(run.contains("expected a command string or an array of strings"));
        assert!(!run.contains("untagged"));
    }

    #[test]
    fn systems_pick_their_command() {
        let hooks = parse(
            r#"hooks = [{ run = "r", windows = "w", macos = "m", unix = "u" },
                         { windows = "w" }, { linux = "l" }, { run = "r" }]"#,
        );
        let pick = |i: usize, os: &str| hooks[i].resolve(os).map(|h| h.command);
        assert_eq!(pick(0, "windows"), Some(shell("w")));
        assert_eq!(pick(0, "macos"), Some(shell("m")));
        assert_eq!(pick(0, "linux"), Some(shell("u")));
        assert_eq!(pick(0, "freebsd"), Some(shell("u")));
        assert_eq!(pick(1, "linux"), None);
        assert_eq!(pick(1, "windows"), Some(shell("w")));
        assert_eq!(pick(2, "linux"), Some(shell("l")));
        assert_eq!(pick(3, "windows"), Some(shell("r")));
        // `unix` doesn't apply to Windows, and an unknown system gets `run`.
        let unix_only = parse(r#"hooks = [{ unix = "u", run = "r" }]"#);
        assert_eq!(unix_only[0].resolve("windows").unwrap().command, shell("r"));
        assert_eq!(unix_only[0].resolve("plan9").unwrap().command, shell("u"));
    }

    #[test]
    fn validation() {
        let hooks = parse(
            r#"hooks = ["ok", "  ", [], [""], {}, { run = "x", windows = [] }, { unix = ["p"] }]"#,
        );
        assert!(hooks[0].validate().is_ok());
        assert_eq!(hooks[1].validate().unwrap_err(), "a command is empty");
        assert_eq!(hooks[2].validate().unwrap_err(), "a command has no program");
        assert_eq!(hooks[3].validate().unwrap_err(), "a command has no program");
        assert!(hooks[4].validate().unwrap_err().contains("needs one of"));
        assert_eq!(hooks[5].validate().unwrap_err(), "a command has no program");
        assert!(hooks[6].validate().is_ok());
    }
}
