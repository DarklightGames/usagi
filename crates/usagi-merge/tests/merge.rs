//! Merging versions of a package: the comparison, choices, writing, group
//! rules, plans, and finding a conflict's versions in git.

#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use std::sync::Arc;

use common::builder::*;
use common::index;
use usagi_merge::groups::{Facts, Rules};
use usagi_merge::{
    Auto, Change, Choice, Choices, History, Merge, Plan, Resolved, Side, Unwritten, Version,
};
use usagi_pkg::{ObjectRef, Package, Value};

/// A version of `Things`: each object `(name, value, refers to)` is an
/// `Engine.Actor` with `Value=value` and, if it refers to another,
/// `Other=` that one.
fn things(objects: &[(&str, i32, Option<&str>)]) -> Vec<u8> {
    let mut b = Builder::new();
    let engine = b.package("Engine");
    let actor = b.import("Core", "Class", engine, "Actor");
    let exports: Vec<i32> = objects
        .iter()
        .map(|(name, _, _)| b.export(actor, 0, name))
        .collect();
    for (&export, (_, value, other)) in exports.iter().zip(objects) {
        let mut tags = b.simple("Value", INT, &value.to_le_bytes());
        if let Some(other) = other {
            let at = objects.iter().position(|(n, _, _)| n == other).unwrap();
            tags.extend(b.simple("Other", OBJECT, &index(exports[at])));
        }
        tags.push(0);
        b.set_data(export, tags);
    }
    b.bytes()
}

fn version(label: &str, bytes: Vec<u8>) -> Version {
    Version::read(label.into(), "Things", bytes, Vec::new()).unwrap()
}

/// Base: A=1, B=1, C=1, E=1, F=1. Ours: A=2, no C, E=2, F=5. Theirs:
/// B=2, D=1 (refers to C), E=3, F=5.
fn merge() -> Merge {
    let base = things(&[
        ("A", 1, None),
        ("B", 1, None),
        ("C", 1, None),
        ("E", 1, None),
        ("F", 1, None),
    ]);
    let ours = things(&[
        ("A", 2, None),
        ("B", 1, None),
        ("E", 2, None),
        ("F", 5, None),
    ]);
    let theirs = things(&[
        ("A", 1, None),
        ("B", 2, None),
        ("C", 1, None),
        ("D", 1, Some("C")),
        ("E", 3, None),
        ("F", 5, None),
    ]);
    Merge::new(
        Some(version("base", base)),
        version("ours", ours),
        version("theirs", theirs),
        &Rules::default_with(&[]),
    )
}

fn object(merge: &Merge, path: &str) -> usize {
    merge
        .objects
        .iter()
        .position(|o| o.path == path)
        .unwrap_or_else(|| panic!("no {path}"))
}

/// The value of `path` in `package`, if it's there.
fn value(package: &Package, path: &str) -> Option<i32> {
    let export = (0..package.exports().len())
        .find(|&i| package.path(ObjectRef::Export(i)).as_deref() == Some(path))?;
    let tags: Vec<_> = package
        .properties(export)
        .unwrap()
        .map(Result::unwrap)
        .collect();
    match tags[0].value {
        Value::Int(v) => Some(v),
        ref other => panic!("{other:?}"),
    }
}

#[test]
fn each_object_gets_an_outcome() {
    let merge = merge();
    let outcome = |path| {
        let o = &merge.objects[object(&merge, path)];
        (o.ours_change, o.theirs_change, o.auto)
    };
    assert_eq!(
        outcome("A"),
        (Change::Changed, Change::Unchanged, Auto::Ours)
    );
    assert_eq!(
        outcome("B"),
        (Change::Unchanged, Change::Changed, Auto::Theirs)
    );
    // Ours removed C, theirs' new D refers to it: theirs didn't change C.
    assert_eq!(
        outcome("C"),
        (Change::Removed, Change::Unchanged, Auto::Ours)
    );
    assert_eq!(
        outcome("D"),
        (Change::Unchanged, Change::Added, Auto::Theirs)
    );
    assert_eq!(
        outcome("E"),
        (Change::Changed, Change::Changed, Auto::Conflict)
    );
    assert_eq!(outcome("F"), (Change::Changed, Change::Changed, Auto::Same));
    assert_eq!(merge.objects.len(), 6);
    // No map: one group per group of the package (here, the top).
    assert_eq!(merge.groups, ["(top)"]);
    assert!(!merge.is_map && !merge.two_way());
    assert_eq!(merge.objects[object(&merge, "E")].reference(), "Actor'E'");
    // Each side's properties, from the base.
    let e = &merge.objects[object(&merge, "E")];
    assert_eq!(e.ours_properties[0].new.as_deref(), Some("2"));
    assert_eq!(e.theirs_properties[0].new.as_deref(), Some("3"));
}

#[test]
fn choices_stack_and_undo() {
    let merge = merge();
    let (a, e) = (object(&merge, "A"), object(&merge, "E"));
    let mut history = History::new(Choices::new(&merge));
    let choices = |h: &History| h.choices.clone();
    assert_eq!(choices(&history).resolved(&merge, e), Resolved::Open);
    assert_eq!(choices(&history).open(&merge).collect::<Vec<_>>(), [e]);
    // The package takes theirs: everything does, and nothing is open.
    assert!(history.change(|c| c.package = Choice::Theirs));
    assert_eq!(
        history.choices.resolved(&merge, a),
        Resolved::Side(Side::Theirs)
    );
    assert_eq!(history.choices.open(&merge).count(), 0);
    // The group takes ours; one object theirs.
    assert!(history.change(|c| c.groups[0] = Some(Choice::Ours)));
    assert!(history.change(|c| c.objects[e] = Some(Choice::Theirs)));
    assert_eq!(
        history.choices.resolved(&merge, a),
        Resolved::Side(Side::Ours)
    );
    assert_eq!(
        history.choices.resolved(&merge, e),
        Resolved::Side(Side::Theirs)
    );
    assert_eq!(history.choices.effective(&merge, e), Choice::Theirs);
    assert_eq!(history.choices.group(0), Choice::Ours);
    // A change that changes nothing isn't a step.
    assert!(!history.change(|c| c.objects[e] = Some(Choice::Theirs)));
    assert!(history.undo());
    assert_eq!(
        history.choices.resolved(&merge, e),
        Resolved::Side(Side::Ours)
    );
    assert!(history.undo() && history.undo());
    assert!(!history.undo());
    assert_eq!(history.choices, Choices::new(&merge));
}

#[test]
fn the_merge_is_written_from_the_choices() {
    let merge = merge();
    let mut choices = Choices::new(&merge);
    // E is open.
    assert!(
        matches!(usagi_merge::write(&merge, &choices), Err(Unwritten::Open(open)) if open == ["Actor'E'"])
    );
    // Theirs' E; D refers to C, which ours removed.
    choices.objects[object(&merge, "E")] = Some(Choice::Theirs);
    let broken = choices.broken(&merge);
    assert_eq!(broken.len(), 1);
    assert_eq!(broken[0].from_reference, "Actor'Things.D'");
    assert_eq!(broken[0].to_reference, "Actor'Things.C'");
    assert_eq!(broken[0].from, Some(object(&merge, "D")));
    let error = usagi_merge::write(&merge, &choices).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Actor'Things.D' refers to Actor'Things.C', which is left out"),
        "{error}"
    );
    // Keep C, from theirs.
    choices.objects[object(&merge, "C")] = Some(Choice::Theirs);
    assert!(choices.is_complete(&merge));
    let summary = usagi_merge::summary(&merge, &choices);
    assert_eq!(
        (summary.from_ours, summary.from_theirs, summary.same),
        (1, 4, 1)
    );
    assert_eq!(summary.whole, None);
    let bytes = usagi_merge::write(&merge, &choices).unwrap();
    let mut package = Package::from_bytes(&bytes).unwrap();
    package.name = "Things".into();
    let values: Vec<Option<i32>> = ["A", "B", "C", "D", "E", "F"]
        .iter()
        .map(|p| value(&package, p))
        .collect();
    assert_eq!(
        values,
        [Some(2), Some(2), Some(1), Some(1), Some(3), Some(5)]
    );
    // Ours' order, then what only theirs has.
    let paths: Vec<String> = (0..package.exports().len())
        .map(|i| package.path(ObjectRef::Export(i)).unwrap())
        .collect();
    assert_eq!(paths, ["A", "B", "E", "F", "C", "D"]);
}

#[test]
fn a_merge_that_takes_one_side_is_its_file() {
    let merge = merge();
    let mut choices = Choices::new(&merge);
    choices.package = Choice::Ours;
    let summary = usagi_merge::summary(&merge, &choices);
    assert_eq!(summary.whole, Some(Side::Ours));
    // Ours removed C, and theirs' new D isn't taken.
    assert_eq!(summary.left_out, ["Actor'C'", "Actor'D'"]);
    assert_eq!(
        usagi_merge::write(&merge, &choices).unwrap(),
        *merge.ours.bytes
    );
    choices.package = Choice::Theirs;
    assert_eq!(
        usagi_merge::summary(&merge, &choices).whole,
        Some(Side::Theirs)
    );
    assert_eq!(
        usagi_merge::write(&merge, &choices).unwrap(),
        *merge.theirs.bytes
    );
}

#[test]
fn without_a_base_every_difference_is_a_choice() {
    let ours = things(&[("A", 2, None), ("B", 1, None)]);
    let theirs = things(&[("A", 3, None), ("C", 1, None)]);
    let merge = Merge::new(
        None,
        version("ours", ours),
        version("theirs", theirs),
        &Rules::default_with(&[]),
    );
    assert!(merge.two_way());
    let outcomes: Vec<(String, Change, Change, Auto)> = merge
        .objects
        .iter()
        .map(|o| (o.path.clone(), o.ours_change, o.theirs_change, o.auto))
        .collect();
    assert_eq!(
        outcomes,
        [
            ("A".into(), Change::Changed, Change::Changed, Auto::Conflict),
            ("B".into(), Change::Added, Change::Unchanged, Auto::Conflict),
            ("C".into(), Change::Unchanged, Change::Added, Auto::Conflict),
        ]
    );
    // Ours to theirs.
    assert_eq!(
        merge.objects[0].ours_properties[0].old.as_deref(),
        Some("2")
    );
    assert_eq!(
        merge.objects[0].ours_properties[0].new.as_deref(),
        Some("3")
    );
}

#[test]
fn rules_sort_objects_into_groups() {
    let text = r#"
        [[group]]
        name = "Mine"
        map = true
        class-package = ["@project"]

        [[group]]
        name = "Lights"
        choice = "theirs"
        class = ["Engine.*Light"]

        [[group]]
        name = "Walls"
        path = ["Walls.*"]

        [[group]]
        name = "{class-package}: {class-name} in {group}"
        subclass-of = ["Engine.Actor"]
    "#;
    let rules = Rules::parse(text, &["DH_*".to_string()]).unwrap();
    let group = |map: bool, class: &str, path: &str, chain: &[&str]| {
        let chain: Vec<String> = chain.iter().map(|c| c.to_string()).collect();
        let mut chain = move || chain.clone();
        let (_, name, choice) = rules.group(&mut Facts {
            map,
            class,
            path,
            chain: &mut chain,
        });
        (name, choice)
    };
    assert_eq!(group(true, "DH_Engine.DHMinefield", "M1", &[]).0, "Mine");
    // Not in a map: the next rule.
    assert_eq!(
        group(
            false,
            "DH_Engine.DHMinefield",
            "M1",
            &["DH_Engine.DHMinefield", "Engine.Actor"]
        )
        .0,
        "DH_Engine: DHMinefield in (top)"
    );
    assert_eq!(
        group(false, "Engine.SpotLight", "L", &[]),
        ("Lights".into(), Some(Choice::Theirs))
    );
    assert_eq!(
        group(false, "Engine.Texture", "Walls.Brick", &[]).0,
        "Walls"
    );
    assert_eq!(
        group(false, "Engine.Texture", "Floors.Tile", &["Engine.Texture"]).0,
        "Other"
    );
    // @project with no project matches nothing.
    let none = Rules::parse(text, &[]).unwrap();
    let mut chain = Vec::new;
    let (_, name, _) = none.group(&mut Facts {
        map: true,
        class: "DH_Engine.DHMinefield",
        path: "M1",
        chain: &mut chain,
    });
    assert_eq!(name, "Other");
    // The defaults: a map's cameras, the project's classes, the rest; and
    // by group elsewhere.
    let defaults = Rules::default_with(&["DH_*".to_string()]);
    let named = |map, class, path| {
        let mut chain = Vec::new;
        defaults
            .group(&mut Facts {
                map,
                class,
                path,
                chain: &mut chain,
            })
            .1
    };
    assert_eq!(named(true, "Engine.Camera", "Camera1"), "Editor views");
    assert_eq!(named(true, "DH_Engine.DHSpawnPoint", "S"), "Game");
    assert_eq!(named(true, "Engine.Light", "Light1"), "Engine");
    assert_eq!(named(false, "Engine.Texture", "Walls.Brick"), "Walls");
    // Errors.
    assert!(Rules::parse("[[group]]\nnom = 1", &[]).is_err());
    assert!(Rules::parse("[[group]]\nname = \"x\"\nclass = [\"[\"]", &[]).is_err());
}

#[test]
fn the_project_s_packages_are_the_nearest_include() {
    let dir = tempfile::TempDir::new().unwrap();
    let inner = dir.path().join("Mod").join("Maps");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(dir.path().join("usagi.toml"), "include = [\"Top*\"]\n").unwrap();
    // One without `include` is skipped.
    std::fs::write(
        dir.path().join("Mod").join("usagi.toml"),
        "[build]\nmod = \"x\"\n",
    )
    .unwrap();
    assert_eq!(usagi_merge::groups::project_packages(&inner), ["Top*"]);
    std::fs::write(
        dir.path().join("Mod").join("usagi.toml"),
        "include = [\"DH_*\"]\n",
    )
    .unwrap();
    assert_eq!(usagi_merge::groups::project_packages(&inner), ["DH_*"]);
}

#[test]
fn plans_keep_the_choices() {
    let merge = merge();
    let mut choices = Choices::new(&merge);
    choices.package = Choice::Theirs;
    choices.groups[0] = Some(Choice::Ours);
    choices.objects[object(&merge, "E")] = Some(Choice::Theirs);
    let plan = Plan::of("Maps/Things.rom", Default::default(), &merge, &choices);
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("plans").join("Things.json");
    plan.write(&path).unwrap();
    let read = Plan::read(&path).unwrap();
    assert_eq!(read, plan);
    assert_eq!(read.objects.keys().collect::<Vec<_>>(), ["Actor'E'"]);
    assert_eq!(read.choices(&merge), choices);
    assert!(Plan::read(&dir.path().join("none.json")).is_err());
}

mod git {
    use std::path::Path;
    use std::process::Command;

    use usagi_merge::git::{Pointer, Repo, is_package};

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            status.status.success() || args[0] == "merge",
            "git {args:?}: {}",
            String::from_utf8_lossy(&status.stderr)
        );
    }

    #[test]
    fn pointers_and_packages_are_recognised() {
        let pointer = b"version https://git-lfs.github.com/spec/v1\noid sha256:abcd\nsize 12\n";
        assert_eq!(
            Pointer::parse(pointer),
            Some(Pointer {
                oid: "abcd".into(),
                size: 12
            })
        );
        assert_eq!(
            Pointer::parse(b"version https://git-lfs.github.com/spec/v1\nsize 12\n"),
            None
        );
        assert_eq!(Pointer::parse(b"\x00\x01"), None);
        assert!(is_package("Maps/DH-Thing.ROM") && is_package("a.utx"));
        assert!(!is_package("Classes/Thing.uc") && !is_package("System/Engine.u"));
    }

    #[test]
    fn a_conflict_s_versions_are_found() {
        let dir = tempfile::TempDir::new().unwrap();
        let top = dir.path();
        git(top, &["init", "-q", "-b", "main"]);
        let file = top.join("Things.utx");
        let base = super::things(&[("A", 1, None)]);
        std::fs::write(&file, &base).unwrap();
        git(top, &["add", "."]);
        git(top, &["commit", "-qm", "base"]);
        git(top, &["checkout", "-qb", "other"]);
        std::fs::write(&file, super::things(&[("A", 3, None)])).unwrap();
        git(top, &["commit", "-qam", "theirs"]);
        git(top, &["checkout", "-q", "main"]);
        std::fs::write(&file, super::things(&[("A", 2, None)])).unwrap();
        git(top, &["commit", "-qam", "ours"]);
        git(top, &["merge", "-q", "other"]);
        let repo = Repo::find(top).unwrap();
        let conflicts = repo.conflicts().unwrap();
        assert_eq!(conflicts.len(), 1);
        let conflict = &conflicts[0];
        assert_eq!(conflict.path, "Things.utx");
        let stages: Vec<_> = conflict
            .stages
            .iter()
            .map(|s| s.as_ref().unwrap())
            .collect();
        assert!(stages.iter().all(|s| s.local && s.pointer.is_none()));
        assert_eq!(repo.read(&conflict.path, stages[0], false).unwrap(), base);
        assert_eq!(stages[0].size, base.len() as u64);
        assert!(repo.conflict("Things.utx").unwrap().is_some());
        assert!(repo.conflict("Other.utx").unwrap().is_none());
        assert_eq!(
            repo.stage_at("main~1", "Things.utx").unwrap().blob,
            stages[0].blob
        );
        assert!(repo.stage_at("main", "Missing.utx").is_err());
        let (ours, theirs) = repo.branches();
        assert_eq!(ours.as_deref(), Some("main"));
        assert_eq!(theirs.as_deref(), Some("other"));
        assert!(
            repo.plan_path("Maps/Things.utx")
                .ends_with("usagi-merge/Maps~Things.utx.json")
        );
        // Marking it resolved.
        std::fs::write(&file, &base).unwrap();
        repo.add("Things.utx").unwrap();
        assert!(repo.conflicts().unwrap().is_empty());
        // Setting up the mergetool.
        repo.install("usagi-merge").unwrap();
        let config = std::fs::read_to_string(repo.git_dir.join("config")).unwrap();
        assert!(config.contains("[mergetool \"usagi\"]"), "{config}");
        assert!(config.contains("trustExitCode = true"), "{config}");
        assert!(Repo::find(&std::env::temp_dir().join("no-such-dir-usagi")).is_err());
    }
}

#[test]
fn natural_order_counts_numbers() {
    use usagi_merge::model::natural;
    let mut names = vec!["Light10", "light9", "Light09", "Light", "Brush2"];
    names.sort_by(|a, b| natural(a, b));
    assert_eq!(names, ["Brush2", "Light", "light9", "Light09", "Light10"]);
    let _ = Arc::new(0);
}

mod view {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use usagi_merge::tui::{Outcome, View};
    use usagi_merge::{Choices, History};

    fn screen(terminal: &mut Terminal<TestBackend>, view: &mut View) -> String {
        terminal.draw(|frame| view.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn press(view: &mut View, keys: &str) -> Option<Outcome> {
        let mut outcome = None;
        for c in keys.chars() {
            let code = match c {
                '\t' => KeyCode::Tab,
                '\n' => KeyCode::Enter,
                '\u{1b}' => KeyCode::Esc,
                'J' => KeyCode::Down,
                c => KeyCode::Char(c),
            };
            outcome = view
                .key(KeyEvent::new(code, KeyModifiers::NONE))
                .or(outcome);
        }
        outcome
    }

    #[test]
    fn the_view_resolves_in_bulk_and_writes() {
        let merge = super::merge();
        let mut view = View::new(
            &merge,
            History::new(Choices::new(&merge)),
            ["main".into(), "geo".into()],
        );
        let mut terminal = Terminal::new(TestBackend::new(110, 30)).unwrap();
        let text = screen(&mut terminal, &mut view);
        assert!(text.contains("ours main"), "{text}");
        assert!(text.contains("1 conflict open"), "{text}");
        assert!(text.contains("conflict"), "{text}");
        // What both sides changed the same way (F) is hidden.
        assert!(text.contains("1 same on both hidden (f)"), "{text}");
        assert!(!text.contains(" F "), "{text}");
        // The group takes theirs: D now refers to C, which ours removed.
        press(&mut view, "t");
        let text = screen(&mut terminal, &mut view);
        assert!(text.contains("Theirs"), "{text}");
        assert!(view.dirty);
        // Select every object, take ours for them, then undo it.
        press(&mut view, "\tao");
        let text = screen(&mut terminal, &mut view);
        assert!(text.contains("5 objects take ours"), "{text}");
        press(&mut view, "u");
        // The open conflicts, only what ours changed, ..., then everything.
        press(&mut view, "f");
        let text = screen(&mut terminal, &mut view);
        assert!(text.contains("open conflicts"), "{text}");
        press(&mut view, "fff");
        let text = screen(&mut terminal, &mut view);
        assert!(text.contains("changed by both, differently"), "{text}");
        assert!(!text.contains(" F "), "{text}");
        press(&mut view, "f");
        let text = screen(&mut terminal, &mut view);
        assert!(text.contains("everything, same on both too"), "{text}");
        assert!(text.contains(" F "), "{text}");
        press(&mut view, "fff");
        let text = screen(&mut terminal, &mut view);
        assert!(text.contains("changed only by ours"), "{text}");
        press(&mut view, "/E\n");
        let text = screen(&mut terminal, &mut view);
        assert!(text.contains("No objects here match"), "{text}");
        press(&mut view, "\u{1b}");
        // Open C (the first object after its class), and keep it.
        press(&mut view, "J\n");
        let text = screen(&mut terminal, &mut view);
        assert!(text.contains("Property"), "{text}");
        press(&mut view, "t\u{1b}");
        // The write screen, then help.
        press(&mut view, "w");
        let text = screen(&mut terminal, &mut view);
        assert!(text.contains("Write the merged package"), "{text}");
        assert_eq!(press(&mut view, "\u{1b}?"), None);
        let text = screen(&mut terminal, &mut view);
        assert!(text.contains("Keys"), "{text}");
        assert_eq!(press(&mut view, " q"), Some(Outcome::Quit));
    }
}

#[test]
fn package_flags_are_merged_flag_by_flag() {
    use usagi_pkg::{PackageFlags, set_package_flags_in};
    let flagged = |mut bytes: Vec<u8>, flags: u32| {
        set_package_flags_in(&mut bytes, PackageFlags(flags)).unwrap();
        bytes
    };
    // Base AllowDownload | ClientOptional; ours drops ClientOptional and
    // changes A; theirs sets ServerSideOnly.
    let base = flagged(things(&[("A", 1, None)]), 0x3);
    let ours = flagged(things(&[("A", 2, None)]), 0x1);
    let theirs = flagged(things(&[("A", 1, None)]), 0x7);
    let merge = Merge::new(
        Some(version("base", base)),
        version("ours", ours.clone()),
        version("theirs", theirs.clone()),
        &Rules::default_with(&[]),
    );
    let choices = Choices::new(&merge);
    let summary = usagi_merge::summary(&merge, &choices);
    assert_eq!(summary.whole, Some(Side::Ours));
    assert_eq!(summary.flags.written, PackageFlags(0x5));
    assert_eq!(
        summary.flags.note().unwrap(),
        "package flags AllowDownload, ServerSideOnly (ours AllowDownload, theirs AllowDownload, ClientOptional, ServerSideOnly)"
    );
    // Ours' file but its flags.
    let bytes = usagi_merge::write(&merge, &choices).unwrap();
    assert_eq!(bytes[8..12], 5u32.to_le_bytes());
    assert_eq!(bytes[12..], ours[12..]);
    // Written again, with objects from both sides.
    let merge = Merge::new(
        Some(version(
            "base",
            flagged(things(&[("A", 1, None), ("B", 1, None)]), 0x3),
        )),
        version(
            "ours",
            flagged(things(&[("A", 2, None), ("B", 1, None)]), 0x1),
        ),
        version(
            "theirs",
            flagged(things(&[("A", 1, None), ("B", 2, None)]), 0x7),
        ),
        &Rules::default_with(&[]),
    );
    let choices = Choices::new(&merge);
    assert_eq!(usagi_merge::summary(&merge, &choices).whole, None);
    let bytes = usagi_merge::write(&merge, &choices).unwrap();
    assert_eq!(
        Package::from_bytes(&bytes).unwrap().summary.package_flags,
        PackageFlags(0x5)
    );
    // Without a base, the package's choice's.
    let two_way = Merge::new(
        None,
        version("ours", ours),
        version("theirs", theirs),
        &Rules::default_with(&[]),
    );
    let mut choices = Choices::new(&two_way);
    assert_eq!(
        usagi_merge::summary(&two_way, &choices).flags.written,
        PackageFlags(0x1)
    );
    choices.package = Choice::Theirs;
    assert_eq!(
        usagi_merge::summary(&two_way, &choices).flags.written,
        PackageFlags(0x7)
    );
    // The same flags: nothing to say.
    let same = self::merge();
    assert_eq!(
        usagi_merge::summary(&same, &Choices::new(&same))
            .flags
            .note(),
        None
    );
}

mod animations {
    use super::*;
    use usagi_pkg::archive::NameRef;
    use usagi_pkg::{AnimNotify, AnimSeq, MeshAnimation, MotionChunk, NamedBone};

    /// A version of `Anims`: the set `Set` of one bone (`bone`), whose
    /// sequences are each a name, a length and whether it has a notify,
    /// whose object is `Set.<name>Notify`.
    fn anims(sequences: &[(&str, f32, bool)], bone: &str) -> Vec<u8> {
        let mut b = Builder::new();
        let engine = b.package("Engine");
        let class = b.import("Core", "Class", engine, "MeshAnimation");
        let notify_class = b.import("Core", "Class", engine, "AnimNotify");
        let set = b.export(class, 0, "Set");
        let notifies: Vec<Option<i32>> = sequences
            .iter()
            .map(|(name, _, notify)| {
                notify.then(|| {
                    let n = b.export(notify_class, set, &format!("{name}Notify"));
                    b.set_data(n, vec![0]);
                    n
                })
            })
            .collect();
        let bone = NameRef(b.name(bone));
        let function = NameRef(b.name("None"));
        let animation = MeshAnimation {
            internal_version: 1,
            ref_bones: vec![NamedBone {
                name: bone,
                flags: 0,
                parent: 0,
            }],
            moves: sequences
                .iter()
                .map(|(_, length, _)| MotionChunk {
                    track_time: *length,
                    ..MotionChunk::default()
                })
                .collect(),
            sequences: sequences
                .iter()
                .zip(&notifies)
                .map(|((name, _, _), notify)| AnimSeq {
                    bookmark: Some(0.0),
                    name: NameRef(b.name(name)),
                    num_frames: 1,
                    notifies: notify
                        .iter()
                        .map(|&n| AnimNotify {
                            time: 0.5,
                            function,
                            object: Some(ObjectRef::from_raw(n)),
                        })
                        .collect(),
                    rate: 30.0,
                    ..AnimSeq::default()
                })
                .collect(),
        };
        let data = [vec![0], b.saved(animation)].concat();
        b.set_data(set, data);
        b.bytes()
    }

    fn version(label: &str, bytes: Vec<u8>) -> Version {
        Version::read(label.into(), "Anims", bytes, Vec::new()).unwrap()
    }

    fn merge(base: Option<Vec<u8>>, ours: Vec<u8>, theirs: Vec<u8>) -> Merge {
        Merge::new(
            base.map(|b| version("base", b)),
            version("ours", ours),
            version("theirs", theirs),
            &Rules::default_with(&[]),
        )
    }

    /// The written set's sequences: each name and length.
    fn written(bytes: &[u8]) -> Vec<(String, f32)> {
        let package = Package::from_bytes(bytes).unwrap();
        let export = (0..package.exports().len())
            .find(|&i| package.path(ObjectRef::Export(i)).as_deref() == Some("Set"))
            .unwrap();
        let start = package.native_start(export).unwrap();
        let (set, _) = package.read_native::<MeshAnimation>(export, start).unwrap();
        set.sequences
            .iter()
            .zip(&set.moves)
            .map(|(s, m)| (package.name(s.name.0 as usize).to_string(), m.track_time))
            .collect()
    }

    fn outcomes(merge: &Merge) -> Vec<(String, Change, Change, Auto)> {
        merge
            .objects
            .iter()
            .map(|o| (o.reference(), o.ours_change, o.theirs_change, o.auto))
            .collect()
    }

    #[test]
    fn sequences_both_sides_added_are_merged() {
        // Ours changes B and adds C; theirs adds D, with a notify, and
        // removes E.
        let base = anims(
            &[("A", 1.0, false), ("B", 1.0, false), ("E", 1.0, false)],
            "Root",
        );
        let ours = anims(
            &[
                ("A", 1.0, false),
                ("B", 2.0, false),
                ("E", 1.0, false),
                ("C", 1.0, false),
            ],
            "Root",
        );
        let theirs = anims(
            &[("A", 1.0, false), ("B", 1.0, false), ("D", 1.0, true)],
            "Root",
        );
        let merge = merge(Some(base), ours, theirs);
        assert_eq!(merge.animations.len(), 1);
        assert_eq!(
            outcomes(&merge),
            [
                (
                    "AnimNotify'Set.DNotify'".into(),
                    Change::Unchanged,
                    Change::Added,
                    Auto::Theirs
                ),
                (
                    "Sequence'Set.B'".into(),
                    Change::Changed,
                    Change::Unchanged,
                    Auto::Ours
                ),
                (
                    "Sequence'Set.C'".into(),
                    Change::Added,
                    Change::Unchanged,
                    Auto::Ours
                ),
                (
                    "Sequence'Set.D'".into(),
                    Change::Unchanged,
                    Change::Added,
                    Auto::Theirs
                ),
                (
                    "Sequence'Set.E'".into(),
                    Change::Unchanged,
                    Change::Removed,
                    Auto::Theirs
                ),
            ]
        );
        let b = &merge.objects[1];
        assert_eq!(b.heading(), "Sequences of Set");
        assert_eq!(b.listed(), "B");
        assert_eq!(b.ours_properties[0].name, "Length");
        assert_eq!(b.ours_properties[0].new.as_deref(), Some("2"));
        let mut choices = Choices::new(&merge);
        assert!(choices.is_complete(&merge));
        let bytes = usagi_merge::write(&merge, &choices).unwrap();
        assert_eq!(
            written(&bytes),
            [
                ("A".into(), 1.0),
                ("B".into(), 2.0),
                ("C".into(), 1.0),
                ("D".into(), 1.0)
            ]
        );
        // D's notify left out: D's reference to it breaks.
        choices.objects[0] = Some(Choice::Ours);
        let broken = choices.broken(&merge);
        assert_eq!(broken.len(), 1, "{broken:?}");
        assert_eq!(broken[0].from_reference, "Sequence'Set.D'");
        assert_eq!(broken[0].to_reference, "AnimNotify'Anims.Set.DNotify'");
        // Without D, nothing does.
        choices.objects[3] = Some(Choice::Ours);
        assert!(choices.broken(&merge).is_empty());
        // Theirs' B too: only C is ours'.
        choices.objects[1] = Some(Choice::Theirs);
        let bytes = usagi_merge::write(&merge, &choices).unwrap();
        assert_eq!(
            written(&bytes),
            [("A".into(), 1.0), ("B".into(), 1.0), ("C".into(), 1.0)]
        );
    }

    #[test]
    fn a_sequence_both_changed_is_a_conflict() {
        let base = anims(&[("A", 1.0, false)], "Root");
        let ours = anims(&[("A", 2.0, false)], "Root");
        let theirs = anims(&[("A", 3.0, false)], "Root");
        let merge = merge(Some(base), ours, theirs);
        assert_eq!(
            outcomes(&merge),
            [(
                "Sequence'Set.A'".into(),
                Change::Changed,
                Change::Changed,
                Auto::Conflict
            )]
        );
        let mut choices = Choices::new(&merge);
        assert!(!choices.is_complete(&merge));
        choices.objects[0] = Some(Choice::Theirs);
        // Theirs' file, as it is.
        assert_eq!(
            usagi_merge::write(&merge, &choices).unwrap(),
            *merge.theirs.bytes
        );
        // The same change on both: nothing to choose.
        let merge = super::animations::merge(
            Some(anims(&[("A", 1.0, false)], "Root")),
            anims(&[("A", 2.0, false), ("B", 1.0, false)], "Root"),
            anims(&[("A", 2.0, false), ("C", 1.0, false)], "Root"),
        );
        assert_eq!(merge.objects[0].auto, Auto::Same);
    }

    #[test]
    fn another_skeleton_is_one_object() {
        let base = anims(&[("A", 1.0, false)], "Root");
        let ours = anims(&[("A", 1.0, false), ("B", 1.0, false)], "Root");
        let theirs = anims(&[("A", 1.0, false), ("C", 1.0, false)], "Pelvis");
        let merge = merge(Some(base), ours, theirs);
        assert!(merge.animations.is_empty());
        assert_eq!(
            outcomes(&merge),
            [(
                "MeshAnimation'Set'".into(),
                Change::Changed,
                Change::Changed,
                Auto::Conflict
            )]
        );
    }

    #[test]
    fn without_a_base_every_sequence_that_differs_is_a_choice() {
        let ours = anims(&[("A", 1.0, false), ("B", 1.0, false)], "Root");
        let theirs = anims(&[("A", 2.0, false), ("C", 1.0, false)], "Root");
        let merge = merge(None, ours, theirs);
        assert_eq!(
            outcomes(&merge),
            [
                (
                    "Sequence'Set.A'".into(),
                    Change::Changed,
                    Change::Changed,
                    Auto::Conflict
                ),
                (
                    "Sequence'Set.B'".into(),
                    Change::Added,
                    Change::Unchanged,
                    Auto::Conflict
                ),
                (
                    "Sequence'Set.C'".into(),
                    Change::Unchanged,
                    Change::Added,
                    Auto::Conflict
                ),
            ]
        );
        let mut choices = Choices::new(&merge);
        choices.package = Choice::Ours;
        choices.objects[2] = Some(Choice::Theirs);
        let bytes = usagi_merge::write(&merge, &choices).unwrap();
        assert_eq!(
            written(&bytes),
            [("A".into(), 1.0), ("B".into(), 1.0), ("C".into(), 1.0)]
        );
    }
}
