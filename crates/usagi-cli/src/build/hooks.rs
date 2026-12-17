//! `build.pre-build` and `build.post-build`: commands run around a build.
//!
//! A string is run by the platform's shell, an array is run directly, and a
//! table adds a working directory, environment variables and commands for
//! particular systems (see `usagi_config::Hook`). Output goes straight to the
//! terminal, and stdin is closed.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use usagi_config::{Hook, HookCommand, ResolvedHook};

/// Which end of the build a hook runs at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Pre,
    Post,
}

impl Stage {
    /// The setting's name.
    pub fn name(self) -> &'static str {
        match self {
            Stage::Pre => "pre-build",
            Stage::Post => "post-build",
        }
    }
}

/// The hooks to run and what they run with.
pub struct Hooks {
    pub pre: Vec<Hook>,
    pub post: Vec<Hook>,
    /// Run `post` even if a package failed to compile.
    pub post_on_failure: bool,
    /// The directory a hook runs in, unless it sets `cwd`.
    pub dir: PathBuf,
    /// `USAGI_*` variables set for every hook.
    pub env: Vec<(String, String)>,
    pub verbose: bool,
}

impl Hooks {
    /// Runs the hooks of `stage` in order, with `extra` environment
    /// variables, until one fails. `Ok(false)` if one did (its exit status
    /// is reported); `Err` if one couldn't be started.
    pub fn run(&self, stage: Stage, extra: &[(String, String)]) -> Result<bool, String> {
        let hooks = match stage {
            Stage::Pre => &self.pre,
            Stage::Post => &self.post,
        };
        for (index, hook) in hooks.iter().enumerate() {
            let Some(hook) = hook.resolve(std::env::consts::OS) else {
                continue;
            };
            let what = format!("{}[{}]", stage.name(), index);
            let shown = display(&hook.command);
            if self.verbose {
                println!("Running {}: {}", what, shown);
            }
            let status = self.spawn(stage, &hook, extra, &what, &shown)?;
            if !status.success() {
                eprintln!(
                    "usagi: build.{} failed ({}): {}",
                    what,
                    describe(status),
                    shown
                );
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn spawn(
        &self,
        stage: Stage,
        hook: &ResolvedHook,
        extra: &[(String, String)],
        what: &str,
        shown: &str,
    ) -> Result<ExitStatus, String> {
        let dir = match &hook.cwd {
            Some(cwd) => self.dir.join(cwd),
            None => self.dir.clone(),
        };
        let mut command = command(&hook.command);
        command
            .current_dir(&dir)
            .stdin(Stdio::null())
            .env("USAGI_STAGE", stage.name())
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .envs(extra.iter().map(|(k, v)| (k, v)))
            .envs(&hook.env);
        command.status().map_err(|e| {
            format!(
                "build.{}: can't run {:?} in {}: {}",
                what,
                shown,
                dir.display(),
                e
            )
        })
    }
}

/// The command for `hook`: through the platform's shell for a string.
fn command(hook: &HookCommand) -> Command {
    match hook {
        HookCommand::Shell(line) => shell(line),
        HookCommand::Argv(argv) => {
            let mut command = Command::new(&argv[0]);
            command.args(&argv[1..]);
            command
        }
    }
}

#[cfg(windows)]
fn shell(line: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new("cmd");
    // `/S` strips the outer quotes, so that `line` reaches `cmd` as written.
    command
        .args(["/D", "/S", "/C"])
        .raw_arg(format!("\"{}\"", line));
    command
}

#[cfg(not(windows))]
fn shell(line: &str) -> Command {
    let mut command = Command::new("sh");
    command.arg("-c").arg(line);
    command
}

/// A command as it's shown in messages.
fn display(hook: &HookCommand) -> String {
    match hook {
        HookCommand::Shell(line) => line.clone(),
        HookCommand::Argv(argv) => argv.join(" "),
    }
}

fn describe(status: ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exit status {}", code),
        None => "terminated".to_string(),
    }
}

/// `path` as a value for an environment variable.
pub fn env_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays_commands() {
        assert_eq!(display(&HookCommand::Shell("a && b".into())), "a && b");
        assert_eq!(
            display(&HookCommand::Argv(vec!["p".into(), "x".into()])),
            "p x"
        );
    }

    #[test]
    fn stage_names() {
        assert_eq!(Stage::Pre.name(), "pre-build");
        assert_eq!(Stage::Post.name(), "post-build");
    }
}
