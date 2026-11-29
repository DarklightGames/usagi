//! Running UCC, the Unreal Engine 2 command-line tool.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use super::find_ci;
use super::progress::Ticker;

/// Lines of UCC output that are only progress, hidden unless `--verbose`.
const NOISE_PREFIXES: &[&str] = &[
    "Analyzing...",
    "Parsing ",
    "Compiling ",
    "Importing Defaults for ",
    "Weapon exported successfully:",
    "Vehicle exported successfully:",
    "Mutator exported successfully:",
    "Game exported successfully:",
    "... deferring",
];

pub fn is_noise(line: &str) -> bool {
    let line = line.trim();
    line.is_empty() || NOISE_PREFIXES.iter().any(|p| line.starts_with(p))
}

const DUMPINT: &str = "Editor.DumpIntCommandlet";

/// The command line of the DumpInt that exports `package`, with
/// `extra_args`.
fn dumpint_args(package: &str, extra_args: &[String]) -> Vec<String> {
    let mut args = vec![DUMPINT.to_string(), format!("{}.u", package)];
    args.extend(extra_args.iter().cloned());
    // Its own log, so that UCC.log stays the build's.
    args.push(format!("-LOG={}", log_name(package)));
    args
}

/// DumpInt treats every word of its command line as a package to export,
/// except `-auto` and `-mod=`, including its own name and options such as
/// `-ini=` and `-LOG=` (which UCC reads, see `FOutputDeviceFile.h`), so it
/// reports this error for them, and counts it (see
/// `UDumpIntCommandlet.cpp`). Whether `line` is one, for a word of
/// `args` (from [`dumpint_args`]) other than the package, its second.
fn is_dumpint_self_match(line: &str, args: &[String]) -> bool {
    let Some(word) = line
        .trim()
        .strip_prefix("No packages found matching ")
        .and_then(|rest| rest.strip_suffix('!'))
    else {
        return false;
    };
    args.iter()
        .enumerate()
        .any(|(i, arg)| i != 1 && arg == word)
}

/// Whether DumpInt's `output`, run with `args`, reports no errors besides
/// the words of its own command line.
fn dumpint_succeeded(status_ok: bool, output: &str, args: &[String]) -> bool {
    if status_ok {
        return true;
    }
    let errors = output.lines().find_map(|line| {
        let count = line
            .trim()
            .strip_prefix("Failure - ")?
            .split_once(" error(s)")?
            .0;
        count.trim().parse::<usize>().ok()
    });
    let quirks = output
        .lines()
        .filter(|line| is_dumpint_self_match(line, args))
        .count();
    quirks > 0 && errors == Some(quirks)
}

/// The ANSI colour for a line of UCC output, if it's an error or warning:
/// one rewritten as `path:line: error: message`, or one of UCC's own.
pub fn line_color(line: &str) -> Option<&'static str> {
    let line = line.trim_start();
    if line.contains(": error: ")
        || line.contains(": Error")
        || line.starts_with("Error")
        || line.starts_with("Failure")
    {
        Some("91")
    } else if line.contains(": warning: ")
        || line.contains("Warning, ")
        || line.starts_with("Warning")
    {
        Some("93")
    } else {
        None
    }
}

#[derive(Clone)]
pub struct Ucc {
    /// `UCC.exe` itself on Windows; elsewhere, the program that runs it.
    program: String,
    /// `UCC.exe`'s file name, when it's run by another program.
    exe: Option<String>,
    sys_dir: PathBuf,
}

/// The result of exporting one package's localization.
#[derive(Debug, Clone)]
pub struct DumpResult {
    pub package: String,
    pub ok: bool,
    /// What to show about it: UCC's output, and why it failed.
    pub lines: Vec<String>,
}

impl Ucc {
    pub fn find(sys_dir: &Path, wine: &str) -> Result<Self, String> {
        let exe = find_ci(sys_dir, "UCC.exe").ok_or_else(|| {
            format!(
                "UCC.exe not found in {} (is the SDK installed?)",
                sys_dir.display()
            )
        })?;
        let (program, exe) = if cfg!(windows) {
            (exe.to_string_lossy().into_owned(), None)
        } else {
            let name = exe.file_name().expect("a file name").to_string_lossy();
            (wine.to_string(), Some(name.into_owned()))
        };
        Ok(Ucc {
            program,
            exe,
            sys_dir: sys_dir.to_path_buf(),
        })
    }

    fn command(&self, args: &[String]) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args(&self.exe)
            .args(args)
            .current_dir(&self.sys_dir)
            .env("WINEDEBUG", "-all")
            .stdin(Stdio::null());
        command
    }

    /// Runs UCC with `args`, passing each line of its output to `on_line`
    /// as it comes.
    pub fn run_streaming(
        &self,
        args: &[String],
        on_line: &mut dyn FnMut(&str),
    ) -> Result<ExitStatus, String> {
        let mut child = self
            .command(args)
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("could not run {}: {}", self.program, e))?;
        let mut stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            match stdout.read_until(b'\n', &mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    // UCC's output is single-byte, like its sources.
                    let line: String = buffer.iter().map(|&b| b as char).collect();
                    on_line(line.trim_end_matches(['\r', '\n']));
                }
            }
        }
        child.wait().map_err(|e| e.to_string())
    }

    /// Starts exporting localization in the background (see [`Exporter`]),
    /// with `extra_args` given to each DumpInt, `jobs` at most at once and
    /// `limit` at first. `packages` are those that may be queued: any `.int`
    /// already written for them is removed first, since one left by an
    /// interrupted build would look like success.
    pub fn exporter(
        &self,
        packages: &[&str],
        extra_args: &[String],
        jobs: usize,
        limit: usize,
        ticker: Ticker,
    ) -> Result<Exporter, String> {
        for package in packages {
            if let Some(path) = find_ci(&self.sys_dir, &format!("{}.int", package)) {
                std::fs::remove_file(&path).map_err(|e| format!("{}: {}", path.display(), e))?;
            }
        }
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue {
                limit,
                ..Queue::default()
            }),
            changed: Condvar::new(),
        });
        let workers = (0..jobs.max(1))
            .map(|_| {
                let ucc = self.clone();
                let extra_args = extra_args.to_vec();
                let shared = Arc::clone(&shared);
                let ticker = ticker.clone();
                thread::spawn(move || {
                    // Each export is a whole UCC (under Wine, elsewhere).
                    crate::check::lower_priority();
                    while let Some(package) = shared.next() {
                        let args = dumpint_args(&package, &extra_args);
                        let output = ucc.command(&args).output().map_err(|e| e.to_string());
                        ticker.tick();
                        shared.done(package, output);
                    }
                })
            })
            .collect();
        Ok(Exporter {
            ucc: self.clone(),
            extra_args: extra_args.to_vec(),
            shared,
            workers,
            queued: Vec::new(),
        })
    }

    /// What exporting `package` came to. A package fails if UCC fails. A
    /// package with no localizable strings gets no `.int` file, which is
    /// only an error when UCC failed too.
    fn dump_result(
        &self,
        package: String,
        args: &[String],
        output: &Result<Output, String>,
    ) -> DumpResult {
        if let Some(path) = find_ci(&self.sys_dir, &log_name(&package)) {
            let _ = std::fs::remove_file(path);
        }
        let int_written = find_ci(&self.sys_dir, &format!("{}.int", package)).is_some();
        let mut lines = Vec::new();
        let ok = match output {
            Ok(o) => {
                let text: String = [&o.stdout, &o.stderr]
                    .iter()
                    .flat_map(|bytes| bytes.iter().map(|&b| b as char))
                    .collect();
                lines.extend(
                    text.lines()
                        .filter(|line| !is_dumpint_self_match(line, args))
                        .map(|line| line.trim_end_matches('\r').to_string()),
                );
                let ok = dumpint_succeeded(o.status.success(), &text, args);
                if !ok && !int_written {
                    lines.push(format!("{}: no {}.int was written", package, package));
                }
                ok
            }
            Err(e) => {
                lines.push(format!(
                    "{}: could not run {}: {}",
                    package, self.program, e
                ));
                false
            }
        };
        DumpResult { package, ok, lines }
    }
}

/// The log a package's DumpInt writes, in the `System` folder.
fn log_name(package: &str) -> String {
    format!("usagi-dumpint-{}.log", package)
}

/// Exports packages' localization in the background, each with a DumpInt of
/// its own, as they're queued: a package can be exported as soon as UCC has
/// compiled it, while it compiles the rest. At most `limit` run at once,
/// which can be raised once the compile is done.
pub struct Exporter {
    ucc: Ucc,
    extra_args: Vec<String>,
    shared: Arc<Shared>,
    workers: Vec<thread::JoinHandle<()>>,
    /// The packages queued, in order.
    queued: Vec<String>,
}

struct Shared {
    queue: Mutex<Queue>,
    /// Signalled when a package is queued or finishes, or the limit changes.
    changed: Condvar,
}

#[derive(Default)]
struct Queue {
    pending: VecDeque<String>,
    limit: usize,
    running: usize,
    /// Whether no more packages will be queued.
    closed: bool,
    outputs: HashMap<String, Result<Output, String>>,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue
            .lock()
            .expect("no worker panics holding the lock")
    }

    fn update(&self, change: impl FnOnce(&mut Queue)) {
        change(&mut self.lock());
        self.changed.notify_all();
    }

    /// Waits for a package to export, if any is left.
    fn next(&self) -> Option<String> {
        let mut queue = self.lock();
        loop {
            if queue.running < queue.limit
                && let Some(package) = queue.pending.pop_front()
            {
                queue.running += 1;
                return Some(package);
            }
            if queue.closed && queue.pending.is_empty() {
                return None;
            }
            queue = self
                .changed
                .wait(queue)
                .expect("no worker panics holding the lock");
        }
    }

    fn done(&self, package: String, output: Result<Output, String>) {
        self.update(|queue| {
            queue.running -= 1;
            queue.outputs.insert(package, output);
        });
    }
}

impl Exporter {
    /// Queues `package`, unless it's been queued already.
    pub fn push(&mut self, package: &str) {
        if self.queued.iter().any(|q| q.eq_ignore_ascii_case(package)) {
            return;
        }
        self.queued.push(package.to_string());
        self.shared
            .update(|queue| queue.pending.push_back(package.to_string()));
    }

    /// Lets up to `limit` exports run at once.
    pub fn set_limit(&self, limit: usize) {
        self.shared.update(|queue| queue.limit = limit);
    }

    /// Waits for every queued package's export, and returns what each came
    /// to, in the order they were queued.
    pub fn finish(mut self) -> Vec<DumpResult> {
        self.close();
        for worker in std::mem::take(&mut self.workers) {
            worker.join().expect("dumpint worker");
        }
        let mut outputs = std::mem::take(&mut self.shared.lock().outputs);
        std::mem::take(&mut self.queued)
            .into_iter()
            .map(|package| {
                let output = outputs.remove(&package).expect("every queued package ran");
                let args = dumpint_args(&package, &self.extra_args);
                self.ucc.dump_result(package, &args, &output)
            })
            .collect()
    }

    /// No more packages will be queued; those queued still run, at least one
    /// at a time.
    fn close(&self) {
        self.shared.update(|queue| {
            queue.closed = true;
            queue.limit = queue.limit.max(1);
        });
    }
}

impl Drop for Exporter {
    /// Exports already running finish by themselves; the others don't start.
    fn drop(&mut self) {
        if !self.workers.is_empty() {
            self.shared.update(|queue| queue.pending.clear());
            self.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_lines() {
        assert!(is_noise("Parsing Foo"));
        assert!(is_noise("   "));
        assert!(!is_noise(r"Z:\Foo\Classes\A.uc(3) : Error, Bad expression"));
        assert_eq!(line_color(r"A.uc(3) : Error, Bad"), Some("91"));
        assert_eq!(line_color(r"A.uc(3) : Warning, Unused"), Some("93"));
        assert_eq!(line_color(r"A.uc(3) : ExecWarning, Odd"), Some("93"));
        assert_eq!(line_color("A.uc:3: error: Bad"), Some("91"));
        assert_eq!(line_color("A.uc:3: warning: Unused"), Some("93"));
        assert_eq!(line_color("Success - 0 error(s)"), None);
    }

    #[test]
    fn dumpint_tolerates_matching_its_own_command_line() {
        let args = dumpint_args("A", &["-mod=Mod".to_string()]);
        let quirk = "No packages found matching Editor.DumpIntCommandlet!\r\n\
                     Loading ../Mod/System/A.u...\r\nFailure - 1 error(s), 0 warning(s)\r\n";
        assert!(dumpint_succeeded(false, quirk, &args));
        assert!(dumpint_succeeded(true, "", &args));
        // As the real DumpInt reports `-LOG=`.
        let log = "No packages found matching -LOG=usagi-dumpint-A.log!\r\n\
                   No packages found matching Editor.DumpIntCommandlet!\r\n\
                   Loading ../System/A.u...\r\nExported 104 properties.\r\n\
                   Failure - 2 error(s), 0 warning(s)\r\n";
        assert!(dumpint_succeeded(false, log, &args));
        assert!(is_dumpint_self_match(
            "No packages found matching -LOG=usagi-dumpint-A.log!\r",
            &args
        ));
        // Not the package itself, nor a word that isn't on the command line.
        assert!(!is_dumpint_self_match(
            "No packages found matching A.u!",
            &args
        ));
        assert!(!is_dumpint_self_match(
            "No packages found matching B.u!",
            &args
        ));
        let real = "No packages found matching Editor.DumpIntCommandlet!\n\
                    Unable to load package 'A.u'\nFailure - 2 error(s), 0 warning(s)\n";
        assert!(!dumpint_succeeded(false, real, &args));
        assert!(!dumpint_succeeded(
            false,
            "Failure - 1 error(s), 0 warning(s)\n",
            &args
        ));
    }
}
