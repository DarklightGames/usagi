//! The versions of a conflicted package in a git repository, read from git
//! and Git LFS.
//!
//! In a conflict, git's index holds the base, ours and theirs as stages 1,
//! 2 and 3. In a repository that keeps packages in Git LFS, each is a
//! pointer, and the package it points to is only on this machine if it's in
//! the local LFS cache. Nothing is downloaded unless asked
//! ([`Stage::read`] with `download`).

use std::path::{Path, PathBuf};
use std::process::Command;

/// The extensions of the packages usagi-merge merges.
pub const PACKAGE_EXTENSIONS: [&str; 6] = ["utx", "usx", "ukx", "uax", "umx", "rom"];

/// Whether `path` is a package usagi-merge merges, by its extension.
pub fn is_package(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| PACKAGE_EXTENSIONS.iter().any(|p| p.eq_ignore_ascii_case(e)))
}

/// A git repository's work tree.
#[derive(Debug, Clone)]
pub struct Repo {
    /// The top of the work tree.
    pub top: PathBuf,
    /// Its git folder (`.git`), absolute.
    pub git_dir: PathBuf,
}

/// A Git LFS pointer: the object's SHA-256 (in hex) and size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pointer {
    pub oid: String,
    pub size: u64,
}

/// The first line of a Git LFS pointer file.
const LFS_POINTER: &str = "version https://git-lfs.github.com/spec/v1\n";

impl Pointer {
    /// The pointer `bytes` are, if they're one.
    pub fn parse(bytes: &[u8]) -> Option<Pointer> {
        let text = std::str::from_utf8(bytes).ok()?.strip_prefix(LFS_POINTER)?;
        let (mut oid, mut size) = (None, None);
        for line in text.lines() {
            if let Some(hex) = line.strip_prefix("oid sha256:") {
                oid = Some(hex.to_string());
            } else if let Some(n) = line.strip_prefix("size ") {
                size = n.parse().ok();
            }
        }
        Some(Pointer {
            oid: oid?,
            size: size?,
        })
    }
}

/// One version of a conflicted file: a stage of git's index.
#[derive(Debug, Clone)]
pub struct Stage {
    /// The blob's object id.
    pub blob: String,
    /// The Git LFS pointer the blob is, if it's one.
    pub pointer: Option<Pointer>,
    /// The package's size: the pointer's, or the blob's.
    pub size: u64,
    /// Whether the package is on this machine: in the LFS cache, or not in
    /// LFS at all.
    pub local: bool,
}

/// A conflicted package.
#[derive(Debug, Clone)]
pub struct Conflict {
    /// Its path in the repository, as git names it (with `/`).
    pub path: String,
    /// Base, ours and theirs; `None` for one that isn't there (a package
    /// added on both sides has no base).
    pub stages: [Option<Stage>; 3],
}

impl Repo {
    /// The repository `dir` is in.
    ///
    /// # Errors
    ///
    /// It isn't in one, or git can't be run.
    pub fn find(dir: &Path) -> Result<Repo, String> {
        let output = git_in(dir, &["rev-parse", "--show-toplevel", "--absolute-git-dir"])?;
        let mut lines = output.lines();
        let (Some(top), Some(git_dir)) = (lines.next(), lines.next()) else {
            return Err("git didn't say where the repository is".into());
        };
        Ok(Repo {
            top: PathBuf::from(top),
            git_dir: PathBuf::from(git_dir),
        })
    }

    fn git(&self, args: &[&str]) -> Result<String, String> {
        git_in(&self.top, args)
    }

    fn git_bytes(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        let output = Command::new("git")
            .arg("-C")
            .arg(&self.top)
            .args(args)
            .output()
            .map_err(|e| format!("can't run git: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(output.stdout)
    }

    /// The conflicted packages, by path.
    ///
    /// # Errors
    ///
    /// git fails.
    pub fn conflicts(&self) -> Result<Vec<Conflict>, String> {
        let listing = self.git_bytes(&["ls-files", "-u", "-z"])?;
        let mut conflicts: Vec<Conflict> = Vec::new();
        for entry in listing.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let entry = String::from_utf8_lossy(entry);
            let Some((info, path)) = entry.split_once('\t') else {
                continue;
            };
            let fields: Vec<&str> = info.split(' ').collect();
            let [_, blob, stage] = fields[..] else {
                continue;
            };
            let Ok(stage @ 1..=3) = stage.parse::<usize>() else {
                continue;
            };
            if !is_package(path) {
                continue;
            }
            let at = match conflicts.iter().position(|c| c.path == path) {
                Some(at) => at,
                None => {
                    conflicts.push(Conflict {
                        path: path.to_string(),
                        stages: [None, None, None],
                    });
                    conflicts.len() - 1
                }
            };
            conflicts[at].stages[stage - 1] = Some(self.stage(blob)?);
        }
        Ok(conflicts)
    }

    /// The conflict of `path` (as git names it), if it's conflicted.
    ///
    /// # Errors
    ///
    /// git fails.
    pub fn conflict(&self, path: &str) -> Result<Option<Conflict>, String> {
        Ok(self.conflicts()?.into_iter().find(|c| c.path == path))
    }

    /// `path` at `revision`, as a stage (to merge versions that aren't a
    /// conflict's).
    ///
    /// # Errors
    ///
    /// git fails: the revision or the path isn't there.
    pub fn stage_at(&self, revision: &str, path: &str) -> Result<Stage, String> {
        let blob = self.git(&["rev-parse", "--verify", &format!("{revision}:{path}")])?;
        self.stage(blob.trim())
    }

    /// The stage whose blob is `blob`.
    fn stage(&self, blob: &str) -> Result<Stage, String> {
        let size: u64 = self
            .git(&["cat-file", "-s", blob])?
            .trim()
            .parse()
            .map_err(|_| "git gave no size".to_string())?;
        // A pointer is small: read only those that might be.
        let pointer = if size < 1024 {
            Pointer::parse(&self.git_bytes(&["cat-file", "blob", blob])?)
        } else {
            None
        };
        let local = pointer.as_ref().is_none_or(|p| self.cached(p).is_some());
        Ok(Stage {
            blob: blob.to_string(),
            size: pointer.as_ref().map_or(size, |p| p.size),
            pointer,
            local,
        })
    }

    /// Where the LFS cache keeps `pointer`'s object, if it's there, whole.
    fn cached(&self, pointer: &Pointer) -> Option<PathBuf> {
        let storage = self
            .git(&["config", "--get", "lfs.storage"])
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map_or_else(|| self.git_dir.join("lfs"), |dir| self.git_dir.join(dir));
        let oid = &pointer.oid;
        let (a, b) = (oid.get(0..2)?, oid.get(2..4)?);
        let path = storage.join("objects").join(a).join(b).join(oid);
        let size = std::fs::metadata(&path).ok()?.len();
        (size == pointer.size).then_some(path)
    }

    /// The package of `stage` of `path`: from git, or the LFS cache, or if
    /// `download`, through Git LFS (which may download it).
    ///
    /// # Errors
    ///
    /// It isn't on this machine and `download` isn't given, or git fails.
    pub fn read(&self, path: &str, stage: &Stage, download: bool) -> Result<Vec<u8>, String> {
        let Some(pointer) = &stage.pointer else {
            return self.git_bytes(&["cat-file", "blob", &stage.blob]);
        };
        if let Some(cached) = self.cached(pointer) {
            return std::fs::read(&cached).map_err(|e| format!("{}: {e}", cached.display()));
        }
        if !download {
            return Err(format!("{path}: its Git LFS object isn't downloaded"));
        }
        let path_arg = format!("--path={path}");
        let bytes = self.git_bytes(&["cat-file", "--filters", &path_arg, &stage.blob])?;
        if Pointer::parse(&bytes).is_some() {
            return Err(format!("{path}: Git LFS didn't download it"));
        }
        Ok(bytes)
    }

    /// Where the plan file of `path` is kept: in `.git/usagi-merge/`.
    pub fn plan_path(&self, path: &str) -> PathBuf {
        let name: String = path
            .chars()
            .map(|c| if c == '/' || c == '\\' { '~' } else { c })
            .collect();
        self.git_dir
            .join("usagi-merge")
            .join(format!("{name}.json"))
    }

    /// The names of the branches being merged, if git can say: ours (the
    /// current branch) and theirs (`MERGE_HEAD`, or what's being rebased or
    /// picked).
    pub fn branches(&self) -> (Option<String>, Option<String>) {
        let name = |args: &[&str]| {
            self.git(args)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && s != "HEAD" && s != "undefined")
        };
        let ours = name(&["rev-parse", "--abbrev-ref", "HEAD"]);
        let theirs = [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "REBASE_HEAD",
        ]
        .iter()
        .find_map(|head| name(&["name-rev", "--name-only", "--no-undefined", head]));
        (ours, theirs)
    }

    /// Marks `path` resolved: `git add`.
    ///
    /// # Errors
    ///
    /// git fails.
    pub fn add(&self, path: &str) -> Result<(), String> {
        self.git(&["add", "--", path]).map(|_| ())
    }

    /// Sets usagi-merge up as git's mergetool `usagi` for the repository,
    /// run as `program`.
    ///
    /// # Errors
    ///
    /// git fails.
    pub fn install(&self, program: &str) -> Result<(), String> {
        let command = format!("{program} \"$BASE\" \"$LOCAL\" \"$REMOTE\" \"$MERGED\"");
        self.git(&["config", "mergetool.usagi.cmd", &command])?;
        self.git(&["config", "mergetool.usagi.trustExitCode", "true"])?;
        Ok(())
    }
}

fn git_in(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| format!("can't run git: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
