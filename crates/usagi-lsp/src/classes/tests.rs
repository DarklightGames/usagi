//! Lookups in a small project on disk, with a mod's root before the game's.

use super::*;

/// `Engine.Actor`, `Engine.Pawn extends Actor` (with a state `Dead`), and
/// `Mod.Gun extends Actor`.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let write = |package: &str, class: &str, text: &str| {
        let folder = dir.path().join(package).join("Classes");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("{class}.uc")), text).unwrap();
    };
    write(
        "Engine",
        "Actor",
        "class Actor extends Object;\n\n// Kills it.\nfunction Die() {}\nfunction Tick(float T) {}\n",
    );
    write(
        "Engine",
        "Pawn",
        "class Pawn extends Actor;\nenum EMood { MOOD_Calm, MOOD_Angry };\nstruct Wound { var int Depth; var EMood Mood; };\n\n/** How well it is. */\nvar int Health;\nvar Gun Weapon;\nstate Dead\n{\n    function Die() {}\n}\n",
    );
    write("Mod", "Gun", "class Gun extends Actor;\nvar int Ammo;\n");
    std::fs::write(dir.path().join("Engine").join("Notes.txt"), "").unwrap();
    std::fs::create_dir_all(dir.path().join("Empty")).unwrap();
    dir
}

const FOO: &str = "class Foo extends Pawn;

function F(Pawn Other)
{
    local array<Gun> Guns;
    local int I;
    local Pawn.Wound Cut;
    local Pawn.EMood Feeling;
    Health = 1;
    Guns.Length = 0;
    I.Bad = 1;
    class'Gun'.static.Die();
    Other.Weapon.Ammo = 2;
    Super.Tick(1.0);
    Super(Actor).Die();
    class'Gun'.default.Ammo = 3;
    Gun(Other).Ammo = 4;
    Nope = 4;
    Cut.Depth = 5;
    Cut.Mood = MOOD_Angry;
    Feeling = MOOD_Calm;
}

state Dead
{
    function G() { Die(); }
}
";

/// What `target` in `FOO` resolves to: its markdown, and where (the file's
/// name and the declaration's text).
fn resolve(classes: &mut Classes, root: &Path, target: Target) -> Option<(String, String, String)> {
    let tree = usagi_core::parse_program(FOO).unwrap();
    let path = root.join("Mine").join("Classes").join("Foo.uc");
    let current = Current {
        path: path.clone(),
        tree: Some((&tree.symbols, &tree.comments, FOO)),
    };
    let found = classes.resolve(
        &[root.to_path_buf()],
        &Precedences::default(),
        &current,
        &target,
    )?;
    let (file, text) = match &found.place {
        Place::Current(span) => ("Foo.uc".to_string(), FOO[span.clone()].to_string()),
        Place::File(path, source, span) => (
            path.file_name().unwrap().to_string_lossy().into_owned(),
            source.document.text[span.clone()].to_string(),
        ),
    };
    Some((found.markdown, file, text))
}

/// The `n`th member use `name` in `FOO`.
fn member(name: &str, n: usize) -> Target {
    let tree = usagi_core::parse_program(FOO).unwrap();
    let symbols = &tree.symbols;
    let mut members = (symbols.member_uses().iter()).filter(|m| m.name.eq_ignore_ascii_case(name));
    Target::Member(members.nth(n).unwrap().clone())
}

/// The name `name` that `FOO` uses but doesn't declare, or else its member
/// use `name`.
fn target(name: &str) -> Target {
    let tree = usagi_core::parse_program(FOO).unwrap();
    let symbols = &tree.symbols;
    if let Some(used) = symbols
        .unresolved_uses()
        .iter()
        .find(|u| u.name.eq_ignore_ascii_case(name))
    {
        return Target::Use(used.clone());
    }
    let member = (symbols.member_uses().iter()).find(|m| m.name.eq_ignore_ascii_case(name));
    Target::Member(member.unwrap_or_else(|| panic!("{name}")).clone())
}

#[test]
fn inherited_names_and_members_of_other_classes() {
    let project = project();
    let root = project.path();
    let mut classes = Classes::default();
    let (markdown, file, text) = resolve(&mut classes, root, target("Health")).unwrap();
    assert_eq!((file.as_str(), text.as_str()), ("Pawn.uc", "Health"));
    assert_eq!(
        markdown,
        "```unrealscript\nvar int Health;\n```\n*variable in Pawn*\n\n---\n\nHow well it is."
    );
    // Through a member's type, in another package.
    let (_, file, text) = resolve(&mut classes, root, target("Ammo")).unwrap();
    assert_eq!((file.as_str(), text.as_str()), ("Gun.uc", "Ammo"));
    let (markdown, file, _) = resolve(&mut classes, root, target("Tick")).unwrap();
    assert_eq!(file, "Actor.uc");
    assert!(markdown.contains("function Tick(float T)"), "{markdown}");
    // `Super(Actor).Die()` is `Actor`'s.
    let (markdown, ..) = resolve(&mut classes, root, member("Die", 1)).unwrap();
    assert!(markdown.contains("Kills it."), "{markdown}");
    // In a state's code, the state's own function, as the parent declares
    // it.
    let (markdown, file, _) = resolve(&mut classes, root, target("Die")).unwrap();
    assert_eq!(file, "Pawn.uc");
    assert!(markdown.contains("function in Pawn"), "{markdown}");
    assert!(resolve(&mut classes, root, target("Nope")).is_none());
    // A name that isn't a variable or function may be a class: a cast.
    let (markdown, file, _) = resolve(&mut classes, root, target("Gun")).unwrap();
    assert_eq!(file, "Gun.uc");
    assert!(markdown.contains("*class*"), "{markdown}");
    // `class'Gun'.static.Die()` and `class'Gun'.default.Ammo`.
    let (_, file, _) = resolve(&mut classes, root, member("Die", 0)).unwrap();
    assert_eq!(file, "Actor.uc");
    let (_, file, _) = resolve(&mut classes, root, member("Ammo", 1)).unwrap();
    assert_eq!(file, "Gun.uc");
    // An array's elements' class has no `Length`; an `int` has no members.
    assert!(resolve(&mut classes, root, member("Length", 0)).is_none());
    assert!(resolve(&mut classes, root, member("Bad", 0)).is_none());
}

#[test]
fn super_in_a_class_with_no_parent() {
    let text = "class Thing;\nfunction F() { Super.F(); }\n";
    let tree = usagi_core::parse_program(text).unwrap();
    let member = tree.symbols.member_uses()[0].clone();
    let current = Current {
        path: PathBuf::from("Thing.uc"),
        tree: Some((&tree.symbols, &tree.comments, text)),
    };
    let found = Classes::default().resolve(
        &[],
        &Precedences::default(),
        &current,
        &Target::Member(member),
    );
    assert!(found.is_none());
}

#[test]
fn structs_and_enums_named_with_their_class() {
    let project = project();
    let root = project.path();
    let mut classes = Classes::default();
    // A field of a `Class.Struct` local.
    let (markdown, file, text) = resolve(&mut classes, root, member("Depth", 0)).unwrap();
    assert_eq!((file.as_str(), text.as_str()), ("Pawn.uc", "Depth"));
    assert!(markdown.contains("*struct member in Pawn*"), "{markdown}");
    assert!(resolve(&mut classes, root, member("Mood", 0)).is_some());
    // Values of the enum, inherited here; and a struct's missing field.
    let (markdown, ..) = resolve(&mut classes, root, target("MOOD_Calm")).unwrap();
    assert!(markdown.contains("*enum value in Pawn*"), "{markdown}");
    let source = FOO.replace("Cut.Depth", "Cut.Nope");
    let tree = usagi_core::parse_program(&source).unwrap();
    let nope = (tree.symbols.member_uses().iter()).find(|m| m.name.eq_ignore_ascii_case("Nope"));
    let current = Current {
        path: root.join("Mine").join("Classes").join("Foo.uc"),
        tree: Some((&tree.symbols, &tree.comments, &source)),
    };
    let target = Target::Member(nope.unwrap().clone());
    let found = classes.resolve(
        &[root.to_path_buf()],
        &Precedences::default(),
        &current,
        &target,
    );
    assert!(found.is_none());
}

/// A type named alone in a declaration that the file doesn't declare: an
/// inherited struct or enum, or else a class.
#[test]
fn inherited_types_named_in_declarations() {
    let project = project();
    let root = project.path();
    let mut classes = Classes::default();
    let as_type = |name: &str| {
        Target::Use(UnresolvedUse {
            name: usagi_core::ast::Identifier::new(name),
            span: usagi_core::ast::AstSpan {
                start: 0,
                end: 0,
                line: None,
            },
            scope: usagi_core::symbols::ScopeId::CLASS,
            namespaces: vec![Namespace::Type],
            kind: ReferenceKind::Name,
            instance: false,
        })
    };
    let (markdown, file, text) = resolve(&mut classes, root, as_type("EMood")).unwrap();
    assert_eq!((file.as_str(), text.as_str()), ("Pawn.uc", "EMood"));
    assert!(markdown.contains("*enum in Pawn*"), "{markdown}");
    let (_, file, text) = resolve(&mut classes, root, as_type("Wound")).unwrap();
    assert_eq!((file.as_str(), text.as_str()), ("Pawn.uc", "Wound"));
    let (markdown, file, _) = resolve(&mut classes, root, as_type("Gun")).unwrap();
    assert_eq!(file, "Gun.uc");
    assert!(markdown.contains("*class*"), "{markdown}");
}

/// `Thing` declares an enum and a function that takes a `Mod.Gun` whose
/// class `Gun` declares nothing it uses: values of another class's enum are
/// found through the classes the document declares things with.
#[test]
fn values_of_other_classes_enums() {
    let project = project();
    let root = project.path();
    let folder = root.join("Mod").join("Classes");
    std::fs::write(
        folder.join("Radio.uc"),
        "class Radio extends Actor;\nenum EAnswer { ANSWER_Yes, ANSWER_No };\nstruct Reply { var EAnswer A; };\n",
    )
    .unwrap();
    let text = "class Caller extends Actor;\nfunction F(Radio.Reply R) { if (R.A == ANSWER_No) { Gone = 1; Radio(R).X = 2; } }\n";
    let tree = usagi_core::parse_program(text).unwrap();
    let current = Current {
        path: root.join("Mine").join("Classes").join("Caller.uc"),
        tree: Some((&tree.symbols, &tree.comments, text)),
    };
    let mut classes = Classes::default();
    let used = |name: &str| {
        let uses = tree.symbols.unresolved_uses();
        Target::Use(
            uses.iter()
                .find(|u| u.name.eq_ignore_ascii_case(name))
                .unwrap()
                .clone(),
        )
    };
    let roots = [root.to_path_buf()];
    let found = classes.resolve(
        &roots,
        &Precedences::default(),
        &current,
        &used("ANSWER_No"),
    );
    assert!(found.unwrap().markdown.contains("*enum value in Radio*"));
    assert!(
        classes
            .resolve(&roots, &Precedences::default(), &current, &used("Gone"))
            .is_none()
    );

    // What highlighting is told: the enum value; nothing for what isn't
    // found.
    let uses = tree.symbols.unresolved_uses();
    let classified = classes.classify(&roots, &Precedences::default(), &current, uses);
    // A class's name (a cast) is a class.
    use crate::semantic::Kind;
    let at = |name: &str| text.find(name).unwrap();
    assert_eq!(
        classified,
        vec![
            (at("ANSWER_No"), (Kind::EnumMember, 0)),
            (at("Radio("), (Kind::Class, 0))
        ]
    );
}

#[test]
fn classes_by_name() {
    let project = project();
    let root = project.path();
    let mut classes = Classes::default();
    let (markdown, file, text) =
        resolve(&mut classes, root, Target::Class("pawn".to_string())).unwrap();
    assert_eq!((file.as_str(), text.as_str()), ("Pawn.uc", "Pawn"));
    assert!(markdown.starts_with("```unrealscript\nclass Pawn extends Actor;\n```\n*class*"));
    // The document's own class is its tree's.
    let (_, file, _) = resolve(&mut classes, root, Target::Class("Foo".to_string())).unwrap();
    assert_eq!(file, "Foo.uc");
    assert!(resolve(&mut classes, root, Target::Class("Nope".to_string())).is_none());
    // A struct, named with its class.
    let qualified = |class: &str, name: &str| Target::Type {
        class: class.to_string(),
        name: name.to_string(),
    };
    let (markdown, file, text) = resolve(&mut classes, root, qualified("Pawn", "Wound")).unwrap();
    assert_eq!((file.as_str(), text.as_str()), ("Pawn.uc", "Wound"));
    assert!(markdown.contains("*struct in Pawn*"), "{markdown}");
    assert!(resolve(&mut classes, root, qualified("Pawn", "Nope")).is_none());
    assert!(resolve(&mut classes, root, qualified("Nope", "Wound")).is_none());
    // From a document that has never parsed.
    let current = Current {
        path: root.join("Broken.uc"),
        tree: None,
    };
    let target = Target::Class("Gun".to_string());
    let found = classes.resolve(
        &[root.to_path_buf()],
        &Precedences::default(),
        &current,
        &target,
    );
    assert!(matches!(found.unwrap().place, Place::File(..)));
}

#[test]
fn files_are_read_again_when_they_change() {
    let project = project();
    let root = project.path();
    let mut classes = Classes::default();
    assert!(resolve(&mut classes, root, target("Health")).is_some());
    // A new class, and a changed one.
    let pawn = root.join("Engine").join("Classes").join("Pawn.uc");
    std::fs::write(&pawn, "class Pawn extends Actor;\nvar int Life;\n").unwrap();
    let later = SystemTime::now() + std::time::Duration::from_secs(10);
    std::fs::File::options()
        .write(true)
        .open(&pawn)
        .unwrap()
        .set_modified(later)
        .unwrap();
    assert!(resolve(&mut classes, root, target("Health")).is_none());
}
