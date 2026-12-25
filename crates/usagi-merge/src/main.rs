//! `usagi-merge`: merges two versions of an Unreal Engine 2 package object
//! by object, as a git mergetool or on its own. See `docs/MERGE.md`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, ValueEnum};
use usagi_merge::git::{Pointer, Repo};
use usagi_merge::tui::{self, Picked, View};
use usagi_merge::{Choice, Choices, History, Merge, Plan, Rules, Version, plan::Versions};

/// Merge two versions of an Unreal Engine 2 package (.utx, .usx, .ukx, .uax,
/// .umx, .rom) object by object.
///
/// With no files, lists the repository's conflicted packages. With four,
/// runs as git's mergetool: `usagi-merge --install` sets that up, then
/// `git mergetool --tool=usagi`.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// BASE LOCAL REMOTE MERGED, as git mergetool gives them; or a
    /// conflicted package to open; or nothing, for the list.
    files: Vec<PathBuf>,
    /// Set usagi-merge up as git's mergetool `usagi` in this repository.
    #[arg(long)]
    install: bool,
    /// Merge the versions of FILE at three revisions (base, ours, theirs)
    /// rather than a conflict's, to try a merge. Needs --output.
    #[arg(long, num_args = 3, value_names = ["BASE", "OURS", "THEIRS"])]
    revisions: Option<Vec<String>>,
    /// The rules that sort objects into groups (TOML). Default:
    /// `usagi-merge.toml` at the top of the repository, or the built-in
    /// rules.
    #[arg(long, value_name = "FILE")]
    groups: Option<PathBuf>,
    /// Print the built-in group rules, to copy and change.
    #[arg(long)]
    print_groups: bool,
    /// Don't show the view: write the merge if nothing is left to decide,
    /// or say what is and fail.
    #[arg(long)]
    apply: bool,
    /// The choice for the whole package.
    #[arg(long, value_enum)]
    package: Option<ChoiceArg>,
    /// A group's choice, as NAME=ours|theirs|auto. Repeatable.
    #[arg(long = "group", value_name = "NAME=SIDE")]
    group: Vec<String>,
    /// The choice for the objects matching PATTERN (`Class'Path'` or a
    /// path, with * and ?), as PATTERN=ours|theirs|auto. Repeatable.
    #[arg(long = "object", value_name = "PATTERN=SIDE")]
    object: Vec<String>,
    /// The plan file to start from (and to save to). Default: the one in
    /// `.git/usagi-merge/` for the package.
    #[arg(long, value_name = "FILE")]
    plan: Option<PathBuf>,
    /// Merge without the base: every difference is a choice.
    #[arg(long)]
    no_base: bool,
    /// Download versions that aren't on this machine through Git LFS
    /// without asking.
    #[arg(long)]
    download: bool,
    /// Where to write the merged package. Default: the conflicted file.
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,
}

#[derive(Clone, Copy, ValueEnum)]
enum ChoiceArg {
    Auto,
    Ours,
    Theirs,
}

impl From<ChoiceArg> for Choice {
    fn from(c: ChoiceArg) -> Choice {
        match c {
            ChoiceArg::Auto => Choice::Auto,
            ChoiceArg::Ours => Choice::Ours,
            ChoiceArg::Theirs => Choice::Theirs,
        }
    }
}

fn parse_choice(text: &str) -> Result<Choice, String> {
    match text.to_ascii_lowercase().as_str() {
        "auto" => Ok(Choice::Auto),
        "ours" => Ok(Choice::Ours),
        "theirs" => Ok(Choice::Theirs),
        other => Err(format!("{other:?} isn't ours, theirs or auto")),
    }
}

fn main() -> ExitCode {
    let args = Args::parse();
    match run(&args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("usagi-merge: {e}");
            ExitCode::from(2)
        }
    }
}

/// What a merge works on: its versions, where it's written, and where its
/// plan is saved.
struct Job {
    /// The package's path in the repository, as git names it, or as given.
    path: String,
    /// Where the merged package goes.
    output: PathBuf,
    /// A file of the package in the game (for its name and the game's
    /// packages).
    file: PathBuf,
    bytes: [Option<Vec<u8>>; 3],
    plan: Option<PathBuf>,
    versions: Versions,
    names: [String; 2],
}

fn run(args: &Args) -> Result<ExitCode, String> {
    if args.print_groups {
        print!("{}", usagi_merge::DEFAULT_RULES);
        return Ok(ExitCode::SUCCESS);
    }
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let repo = Repo::find(&cwd);
    if args.install {
        let repo = repo?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let program = exe.to_string_lossy().replace('\\', "/");
        repo.install(&format!("\"{program}\""))?;
        println!(
            "usagi-merge is git's mergetool `usagi` in {}: run `git mergetool --tool=usagi`, \
             or set merge.tool to usagi to make it the default.",
            repo.top.display()
        );
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(revisions) = &args.revisions {
        let [file] = &args.files[..] else {
            return Err("--revisions needs the package's file".into());
        };
        let repo = repo?;
        let output = args
            .output
            .clone()
            .ok_or("--revisions needs --output, so that nothing in the work tree is written")?;
        let job = revisions_job(&repo, revisions, file, output, args)?;
        return merge(args, Some(&repo), job);
    }
    match args.files.len() {
        4 => {
            let job = mergetool_job(repo.as_ref().ok(), args)?;
            merge(args, repo.as_ref().ok(), job)
        }
        0 | 1 => standalone(args, &repo?),
        _ => Err("give BASE LOCAL REMOTE MERGED, one conflicted package, or nothing".into()),
    }
}

/// The path of `file` in the repository, as git names it.
fn repo_path(repo: &Repo, file: &Path) -> Option<String> {
    let file = std::path::absolute(file).ok()?;
    let file = file.canonicalize().unwrap_or(file);
    let top = repo.top.canonicalize().unwrap_or_else(|_| repo.top.clone());
    let relative = file.strip_prefix(&top).ok()?;
    Some(
        relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

fn branch_names(repo: Option<&Repo>) -> [String; 2] {
    let (ours, theirs) = repo.map(Repo::branches).unwrap_or_default();
    [
        ours.unwrap_or_else(|| "ours".into()),
        theirs.unwrap_or_else(|| "theirs".into()),
    ]
}

fn mergetool_job(repo: Option<&Repo>, args: &Args) -> Result<Job, String> {
    let read = |path: &Path| std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()));
    let [base, local, remote, merged] = &args.files[..] else {
        unreachable!("four files")
    };
    // git gives an empty file (or none) when there's no base.
    let base = match std::fs::read(base) {
        Ok(bytes) if !bytes.is_empty() && !args.no_base => Some(bytes),
        _ => None,
    };
    let bytes = [base, Some(read(local)?), Some(read(remote)?)];
    for (bytes, path) in bytes.iter().zip([None, Some(local), Some(remote)]) {
        if let (Some(bytes), Some(path)) = (bytes, path)
            && Pointer::parse(bytes).is_some()
        {
            return Err(format!(
                "{} is a Git LFS pointer: run usagi-merge through `git mergetool`, which downloads it",
                path.display()
            ));
        }
    }
    let path = repo
        .and_then(|repo| repo_path(repo, merged))
        .unwrap_or_else(|| merged.to_string_lossy().into_owned());
    let versions = repo
        .and_then(|repo| repo.conflict(&path).ok().flatten())
        .map(|conflict| versions_of(&conflict))
        .unwrap_or_default();
    Ok(Job {
        plan: args
            .plan
            .clone()
            .or_else(|| repo.map(|r| r.plan_path(&path))),
        path,
        output: args.output.clone().unwrap_or_else(|| merged.clone()),
        file: merged.clone(),
        bytes,
        versions,
        names: branch_names(repo),
    })
}

fn versions_of(conflict: &usagi_merge::git::Conflict) -> Versions {
    let blob = |i: usize| {
        conflict.stages[i]
            .as_ref()
            .map(|s| s.blob.clone())
            .unwrap_or_default()
    };
    Versions {
        base: blob(0),
        ours: blob(1),
        theirs: blob(2),
    }
}

fn revisions_job(
    repo: &Repo,
    revisions: &[String],
    file: &Path,
    output: PathBuf,
    args: &Args,
) -> Result<Job, String> {
    let path = repo_path(repo, file)
        .ok_or_else(|| format!("{} isn't in the repository", file.display()))?;
    let mut bytes: [Option<Vec<u8>>; 3] = [None, None, None];
    let mut blobs = Vec::new();
    for (i, revision) in revisions.iter().enumerate() {
        if i == 0 && args.no_base {
            blobs.push(String::new());
            continue;
        }
        let stage = repo.stage_at(revision, &path)?;
        blobs.push(stage.blob.clone());
        bytes[i] =
            Some(repo.read(&path, &stage, args.download).map_err(|e| {
                format!("{e} (at {revision}; --download fetches it through Git LFS)")
            })?);
    }
    Ok(Job {
        plan: args.plan.clone(),
        path,
        output,
        file: file.to_path_buf(),
        bytes,
        versions: Versions {
            base: blobs[0].clone(),
            ours: blobs[1].clone(),
            theirs: blobs[2].clone(),
        },
        names: [revisions[1].clone(), revisions[2].clone()],
    })
}

/// The group rules: `--groups`, or `usagi-merge.toml` at the top of the
/// repository, or the built-in ones; `@project` from the usagi.toml above
/// `file`.
fn rules(args: &Args, repo: Option<&Repo>, file: &Path) -> Result<Rules, String> {
    let dir = std::path::absolute(file)
        .ok()
        .and_then(|f| f.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    let project = usagi_merge::groups::project_packages(&dir);
    let path = args.groups.clone().or_else(|| {
        repo.map(|r| r.top.join("usagi-merge.toml"))
            .filter(|p| p.is_file())
    });
    match path {
        Some(path) => {
            let text =
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            Rules::parse(&text, &project).map_err(|e| format!("{}: {e}", path.display()))
        }
        None => Ok(Rules::default_with(&project)),
    }
}

/// The comparison of a job's versions.
fn compare(job: &Job, rules: &Rules) -> Result<Merge, String> {
    let name = usagi_pkg::package_name(&job.file);
    let paths = usagi_runtime::game::search_paths(&job.file);
    let [base, ours, theirs] = &job.bytes;
    let version = |label: &str, bytes: &Option<Vec<u8>>| -> Result<Option<Version>, String> {
        bytes
            .clone()
            .map(|b| Version::read(label.to_string(), &name, b, paths.clone()))
            .transpose()
    };
    let ours = version("ours", ours)?.ok_or("ours isn't there")?;
    let theirs = version("theirs", theirs)?.ok_or("theirs isn't there")?;
    let base = version("base", base)?;
    Ok(Merge::new(base, ours, theirs, rules))
}

/// The choices to start from: the plan's (if it's for these versions), then
/// the command line's.
fn start(args: &Args, job: &Job, merge: &Merge) -> Result<(Choices, Option<String>), String> {
    let mut note = None;
    let mut choices = Choices::new(merge);
    if let Some(path) = &job.plan
        && path.is_file()
    {
        let plan = Plan::read(path)?;
        let same = plan.versions == job.versions || job.versions == Versions::default();
        if same {
            choices = plan.choices(merge);
            note = Some(format!("Picked up the choices saved in {}", path.display()));
        } else {
            note = Some("The saved choices were for other versions: starting over".into());
        }
    }
    if let Some(package) = args.package {
        choices.package = package.into();
    }
    for group in &args.group {
        let (name, side) = group
            .rsplit_once('=')
            .ok_or_else(|| format!("--group {group}: give NAME=SIDE"))?;
        let choice = parse_choice(side)?;
        let index = merge
            .groups
            .iter()
            .position(|g| g.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("--group {group}: no group is called {name}"))?;
        choices.groups[index] = Some(choice);
    }
    for object in &args.object {
        let (pattern, side) = object
            .rsplit_once('=')
            .ok_or_else(|| format!("--object {object}: give PATTERN=SIDE"))?;
        let choice = parse_choice(side)?;
        let glob = globset::GlobBuilder::new(pattern)
            .case_insensitive(true)
            .literal_separator(false)
            .build()
            .map_err(|e| format!("--object {object}: {e}"))?
            .compile_matcher();
        let mut any = false;
        for (i, o) in merge.objects.iter().enumerate() {
            if glob.is_match(&o.path) || glob.is_match(o.reference()) {
                choices.objects[i] = Some(choice);
                any = true;
            }
        }
        if !any {
            return Err(format!("--object {object}: no object that differs matches"));
        }
    }
    Ok((choices, note))
}

fn save_plan(job: &Job, merge: &Merge, choices: &Choices) {
    if let Some(path) = &job.plan {
        let plan = Plan::of(&job.path, job.versions.clone(), merge, choices);
        if let Err(e) = plan.write(path) {
            eprintln!("usagi-merge: {e}");
        }
    }
}

fn write_output(job: &Job, merge: &Merge, choices: &Choices) -> Result<String, String> {
    let bytes = usagi_merge::write(merge, choices).map_err(|e| e.to_string())?;
    let mut temporary = job.output.as_os_str().to_owned();
    temporary.push(".usagi-tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, &bytes)
        .and_then(|_| std::fs::rename(&temporary, &job.output))
        .map_err(|e| {
            let _ = std::fs::remove_file(&temporary);
            format!("{}: {e}", job.output.display())
        })?;
    if let Some(plan) = &job.plan {
        let _ = std::fs::remove_file(plan);
    }
    let s = usagi_merge::summary(merge, choices);
    let mut message = format!(
        "Wrote {} ({} from ours, {} from theirs)",
        job.output.display(),
        s.from_ours,
        s.from_theirs
    );
    if let Some(note) = s.flags.note() {
        message.push_str(&format!(", {note}"));
    }
    if merge.is_map && s.whole.is_none() && s.from_ours > 0 && s.from_theirs > 0 {
        message.push_str(". Rebuild it in UnrealEd (lighting, paths, BSP) before committing");
    }
    Ok(message)
}

/// Merges one job, with the view or (`--apply`) without.
fn merge(args: &Args, repo: Option<&Repo>, job: Job) -> Result<ExitCode, String> {
    let rules = rules(args, repo, &job.file)?;
    if args.apply {
        let merge = compare(&job, &rules)?;
        let (choices, _) = start(args, &job, &merge)?;
        return match write_output(&job, &merge, &choices) {
            Ok(message) => {
                println!("{message}");
                Ok(ExitCode::SUCCESS)
            }
            Err(e) => {
                eprintln!("usagi-merge: {}: {e}", job.path);
                Ok(ExitCode::FAILURE)
            }
        };
    }
    check_terminal()?;
    let mut terminal = ratatui::init();
    let result = interactive(&mut terminal, args, job, rules);
    ratatui::restore();
    match result? {
        Some(message) => {
            println!("{message}");
            Ok(ExitCode::SUCCESS)
        }
        None => Ok(ExitCode::FAILURE),
    }
}

/// Fails if there's no terminal to show the view in.
fn check_terminal() -> Result<(), String> {
    use std::io::IsTerminal;
    if std::io::stdout().is_terminal() {
        Ok(())
    } else {
        Err("there's no terminal to show the merge in: run it in one, or give --apply".into())
    }
}

/// The view over one job; the message of what was written, or `None` if
/// nothing was.
fn interactive(
    terminal: &mut ratatui::DefaultTerminal,
    args: &Args,
    job: Job,
    rules: Rules,
) -> Result<Option<String>, String> {
    let io = |e: std::io::Error| e.to_string();
    let label = format!("Comparing the versions of {}…", job.path);
    let job = std::sync::Arc::new(job);
    let shared = std::sync::Arc::clone(&job);
    let merge = tui::wait(terminal, &label, move || compare(&shared, &rules)).map_err(io)?;
    let Some(merge) = merge else {
        return Ok(None);
    };
    let merge = merge?;
    let (choices, note) = start(args, &job, &merge)?;
    let mut view = View::new(&merge, History::new(choices), job.names.clone());
    if let Some(note) = note {
        view.say(note, false);
    }
    tui::resolve(
        terminal,
        &mut view,
        |view| save_plan(&job, view.merge, &view.history.choices),
        |view| write_output(&job, view.merge, &view.history.choices),
    )
    .map_err(io)
}

/// The repository's conflicted packages, one after another.
fn standalone(args: &Args, repo: &Repo) -> Result<ExitCode, String> {
    let only = match args.files.first() {
        Some(file) => Some(
            repo_path(repo, file)
                .ok_or_else(|| format!("{} isn't in the repository", file.display()))?,
        ),
        None => None,
    };
    let conflicts: Vec<_> = repo
        .conflicts()?
        .into_iter()
        .filter(|c| only.as_ref().is_none_or(|p| c.path.eq_ignore_ascii_case(p)))
        .collect();
    if conflicts.is_empty() {
        println!(
            "{}",
            match &only {
                Some(path) => format!("{path} isn't a conflicted package"),
                None => "No package is conflicted".into(),
            }
        );
        return Ok(ExitCode::SUCCESS);
    }
    let names = branch_names(Some(repo));
    let job = |conflict: &usagi_merge::git::Conflict, bytes: [Option<Vec<u8>>; 3]| {
        let mut bytes = bytes;
        if args.no_base {
            bytes[0] = None;
        }
        Job {
            plan: args
                .plan
                .clone()
                .or_else(|| Some(repo.plan_path(&conflict.path))),
            output: args
                .output
                .clone()
                .unwrap_or_else(|| repo.top.join(&conflict.path)),
            file: repo.top.join(&conflict.path),
            path: conflict.path.clone(),
            bytes,
            versions: versions_of(conflict),
            names: names.clone(),
        }
    };
    if args.apply {
        if args.output.is_some() && conflicts.len() > 1 {
            return Err("--output needs one conflicted package: name it".into());
        }
        let mut code = ExitCode::SUCCESS;
        for conflict in &conflicts {
            let mut bytes: [Option<Vec<u8>>; 3] = [None, None, None];
            for (i, stage) in conflict.stages.iter().enumerate() {
                if let Some(stage) = stage {
                    bytes[i] = Some(
                        repo.read(&conflict.path, stage, args.download)
                            .map_err(|e| format!("{e} (--download fetches it through Git LFS)"))?,
                    );
                }
            }
            if bytes[1].is_none() || bytes[2].is_none() {
                eprintln!("usagi-merge: {}: one side deleted it", conflict.path);
                code = ExitCode::FAILURE;
                continue;
            }
            if merge(args, Some(repo), job(conflict, bytes))? != ExitCode::SUCCESS {
                code = ExitCode::FAILURE;
            }
        }
        return Ok(code);
    }
    check_terminal()?;
    let mut terminal = ratatui::init();
    let mut written = HashSet::new();
    let mut message: Option<(String, bool)> = None;
    let result = (|| -> Result<(), String> {
        loop {
            let conflicts: Vec<_> = repo
                .conflicts()?
                .into_iter()
                .filter(|c| only.as_ref().is_none_or(|p| c.path.eq_ignore_ascii_case(p)))
                .collect();
            let picked = tui::pick(&mut terminal, repo, &conflicts, &written, &mut message)
                .map_err(|e| e.to_string())?;
            let (conflict, bytes) = match picked {
                Picked::Quit => return Ok(()),
                Picked::Refresh => continue,
                Picked::Merge(conflict, bytes) => (conflict, bytes),
            };
            let job = job(&conflict, bytes);
            let rules = rules(args, Some(repo), &job.file)?;
            match interactive(&mut terminal, args, job, rules) {
                Ok(Some(text)) => {
                    written.insert(conflict.path.clone());
                    message = Some((format!("{text}. Next: git add (g)"), false));
                }
                Ok(None) => {}
                Err(e) => message = Some((e, true)),
            }
        }
    })();
    ratatui::restore();
    result?;
    Ok(if written.is_empty() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
