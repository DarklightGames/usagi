// Tests for the index of uses a rename needs.
use std::path::PathBuf;
use usagi_core::project_refs::{self, Resolved, Subject, UseKind};
use usagi_core::symbols::{Namespace, SymbolKind};
use usagi_core::{ClassId, Declaration, Origin, Project, parse_program};

/// A project of `(package, source)` files, kept to read their text.
struct World {
    project: Project,
    sources: Vec<String>,
}

fn build(files: &[(&str, &str)]) -> World {
    let built = files
        .iter()
        .enumerate()
        .map(|(i, (package, source))| {
            let origin = Origin {
                root: 0,
                package: (!package.is_empty()).then(|| package.to_string()),
                path: PathBuf::from(format!("{:03}.uc", i)),
            };
            (origin, parse_program(source).unwrap().symbols)
        })
        .collect();
    World {
        project: Project::build(built),
        sources: files.iter().map(|(_, s)| s.to_string()).collect(),
    }
}

impl World {
    fn class(&self, name: &str) -> ClassId {
        self.project.class(name).unwrap()
    }

    /// The text of each use, with its class's name and its line.
    fn texts(&self, uses: &[project_refs::Use]) -> Vec<String> {
        uses.iter()
            .map(|u| {
                let origin = self.project.origin(u.class);
                let index: usize = origin
                    .path
                    .file_stem()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .parse()
                    .unwrap();
                let source = &self.sources[index];
                let line = source[..u.span.start].matches('\n').count() + 1;
                format!(
                    "{}:{}:{}",
                    self.project.name(u.class),
                    line,
                    &source[u.span.clone()]
                )
            })
            .collect()
    }

    /// The declaration of `name` in `namespace` of `class`.
    fn declared(&self, class: &str, namespace: Namespace, name: &str) -> Declaration {
        self.project
            .lookup(self.class(class), namespace, name)
            .found()
            .unwrap_or_else(|| panic!("{class}.{name}"))
    }

    fn uses(&self, subject: Subject) -> (Vec<String>, Vec<String>) {
        let uses = project_refs::uses(&self.project, subject);
        (self.texts(&uses.found), self.texts(&uses.uncertain))
    }
}

const OBJECT: &str = "class Object;\n";

#[test]
fn a_variable_used_in_other_classes() {
    let world = build(&[
        ("", OBJECT),
        (
            "",
            "class Base extends Object;\n\
             struct Wound { var int Depth; };\n\
             var int Health;\n\
             var Wound Hurt;\n\
             function Heal() { Health = Health + 1; }\n",
        ),
        (
            "",
            "class Kid extends Base;\n\
             var Kid Other;\n\
             function F()\n\
             {\n\
             \x20   Health = 2;\n\
             \x20   Other.Health = 3;\n\
             \x20   default.Health = 4;\n\
             \x20   Hurt.Depth = 1;\n\
             }\n\
             defaultproperties\n\
             {\n\
             \x20   Health=5\n\
             \x20   Hurt=(Depth=3)\n\
             \x20   Begin Object Class=Base Name=B\n\
             \x20       Health=6\n\
             \x20   End Object\n\
             }\n",
        ),
        ("", "class Unrelated extends Object;\nvar int Health;\n"),
    ]);
    let health = world.declared("Base", Namespace::Value, "Health");
    let (found, uncertain) = world.uses(Subject::Declaration(health));
    assert_eq!(
        found,
        [
            "Base:3:Health",
            "Base:5:Health",
            "Base:5:Health",
            "Kid:5:Health",
            "Kid:6:Health",
            "Kid:7:Health",
            "Kid:12:Health",
            "Kid:15:Health",
        ]
    );
    assert!(uncertain.is_empty(), "{uncertain:?}");

    // A struct's member, and the struct.
    let (found, _) = world.uses(Subject::Declaration(
        world
            .project
            .lookup(world.class("Base"), Namespace::Type, "Wound")
            .found()
            .unwrap(),
    ));
    assert_eq!(found, ["Base:2:Wound", "Base:4:Wound"]);
    let depth = world
        .project
        .struct_members(
            world
                .project
                .lookup(world.class("Base"), Namespace::Type, "Wound")
                .found()
                .unwrap(),
        )
        .into_iter()
        .map(|(d, _)| d)
        .next()
        .unwrap();
    let (found, uncertain) = world.uses(Subject::Declaration(depth));
    assert_eq!(found, ["Base:2:Depth", "Kid:8:Depth", "Kid:13:Depth"]);
    assert!(uncertain.is_empty(), "{uncertain:?}");
}

#[test]
fn a_function_and_the_ones_that_override_it() {
    let world = build(&[
        ("", OBJECT),
        (
            "",
            "class Base extends Object;\n\
             delegate OnHit(int A);\n\
             function Hurt(int A) {}\n\
             function Poke() { Hurt(1); }\n",
        ),
        (
            "",
            "class Kid extends Base;\n\
             function Hurt(int A) { Super.Hurt(A); }\n\
             state Angry\n\
             {\n\
             \x20   ignores Hurt;\n\
             \x20   function Hurt(int A) { Global.Hurt(A); }\n\
             }\n\
             function F(Kid Other) { Other.Hurt(2); Hurt(3); }\n\
             defaultproperties\n\
             {\n\
             \x20   OnHit=Hurt\n\
             }\n",
        ),
        (
            "",
            "class Grand extends Kid;\nfunction Hurt(int A) { Super(Base).Hurt(A); }\n",
        ),
        ("", "class Other extends Object;\nfunction Hurt(int A) {}\n"),
    ]);
    let base = world.declared("Base", Namespace::Function, "Hurt");
    let expected = [
        "Base:3:Hurt",
        "Base:4:Hurt",
        "Kid:2:Hurt",
        "Kid:2:Hurt",
        "Kid:5:Hurt",
        "Kid:6:Hurt",
        "Kid:6:Hurt",
        "Kid:8:Hurt",
        "Kid:8:Hurt",
        "Kid:11:Hurt",
        "Grand:2:Hurt",
        "Grand:2:Hurt",
    ];
    // Whichever function of the family it's asked about.
    let kid = world.declared("Kid", Namespace::Function, "Hurt");
    let grand = world.declared("Grand", Namespace::Function, "Hurt");
    for subject in [base, kid, grand] {
        let (found, uncertain) = world.uses(Subject::Declaration(subject));
        let mut found = found;
        found.dedup();
        assert_eq!(found, {
            let mut e = expected.to_vec();
            e.dedup();
            e
        });
        assert!(uncertain.is_empty(), "{uncertain:?}");
    }
}

#[test]
fn a_class_named_everywhere_it_can_be() {
    let world = build(&[
        ("", OBJECT),
        (
            "Engine",
            "class Pawn extends Object dependson(Actor);\nvar int Calm;\nenum EMood { M_Calm };\n",
        ),
        ("Engine", "class Actor extends Object;\n"),
        (
            "Mine",
            "class Hero extends Pawn within Actor;\n\
             var Pawn P;\n\
             var class<Pawn> C;\n\
             var Pawn.EMood Mood;\n\
             var array<Pawn> Many;\n\
             function Pawn F(Pawn A)\n\
             {\n\
             \x20   local Pawn L;\n\
             \x20   L = Pawn(A);\n\
             \x20   L = Pawn(class'Engine.Pawn'.default.Calm);\n\
             \x20   L = Pawn(Pawn'Engine.Thing');\n\
             \x20   return Pawn.default.Calm;\n\
             }\n\
             defaultproperties\n\
             {\n\
             \x20   C=class'Pawn'\n\
             \x20   Begin Object Class=Pawn Name=B\n\
             \x20   End Object\n\
             }\n",
        ),
    ]);
    let (found, uncertain) = world.uses(Subject::Class(world.class("Pawn")));
    assert_eq!(
        found,
        [
            "Pawn:1:Pawn",
            "Hero:1:Pawn",
            "Hero:2:Pawn",
            "Hero:3:Pawn",
            "Hero:4:Pawn",
            "Hero:5:Pawn",
            "Hero:6:Pawn",
            "Hero:6:Pawn",
            "Hero:8:Pawn",
            "Hero:9:Pawn",
            "Hero:10:Pawn",
            "Hero:10:Pawn",
            "Hero:11:Pawn",
            "Hero:11:Pawn",
            "Hero:12:Pawn",
            "Hero:16:Pawn",
            "Hero:17:Pawn",
        ]
    );
    assert!(uncertain.is_empty(), "{uncertain:?}");
    let (found, _) = world.uses(Subject::Class(world.class("Actor")));
    assert_eq!(found, ["Pawn:1:Actor", "Actor:1:Actor", "Hero:1:Actor"]);
    // The enum, written with its class.
    let mood = world.declared("Pawn", Namespace::Type, "EMood");
    let (found, _) = world.uses(Subject::Declaration(mood));
    assert_eq!(found, ["Pawn:3:EMood", "Hero:4:EMood"]);
}

#[test]
fn bare_and_qualified_names_resolve() {
    let world = build(&[
        ("", OBJECT),
        (
            "Engine",
            "class Pawn extends Object;\nenum EMood { M_Calm };\n",
        ),
        (
            "Other",
            "class Pawn extends Object;\nenum EMood { M_Other };\n",
        ),
        ("Mine", "class Hero extends Object;\n"),
    ]);
    let hero = world.class("Hero");
    let pawn_in = |package: &str| world.project.class(&format!("{package}.Pawn")).unwrap();
    let mood = |package: &str| {
        Resolved::Declaration(
            world
                .project
                .lookup(pawn_in(package), Namespace::Type, "EMood")
                .found()
                .unwrap(),
        )
    };
    let resolve = |written: &str| project_refs::resolve_written(&world.project, hero, written);
    // A bare name is a class.
    assert_eq!(
        resolve("Pawn"),
        [Some(Resolved::Class(world.class("Pawn")))]
    );
    // A class and its type; a package and its class; all three.
    assert_eq!(
        resolve("Other.Pawn"),
        [None, Some(Resolved::Class(pawn_in("Other")))]
    );
    assert_eq!(
        resolve("Pawn.EMood"),
        [
            Some(Resolved::Class(world.class("Pawn"))),
            Some(mood("Engine"))
        ]
    );
    assert_eq!(
        resolve("Other.Pawn.EMood"),
        [
            None,
            Some(Resolved::Class(pawn_in("Other"))),
            Some(mood("Other"))
        ]
    );
    assert_eq!(
        resolve("Engine.Pawn.EMood"),
        [
            None,
            Some(Resolved::Class(pawn_in("Engine"))),
            Some(mood("Engine"))
        ]
    );
    // What isn't there.
    assert_eq!(resolve("Nope"), [None]);
    assert_eq!(
        resolve("Pawn.Nope"),
        [Some(Resolved::Class(world.class("Pawn"))), None]
    );
    assert_eq!(resolve("Other.Nope.EMood"), [None, None, None]);
    assert_eq!(resolve("A.B.C.D"), [None, None, None, None]);
    // A bare struct or enum of the class's own chain.
    let own = build(&[
        ("", OBJECT),
        ("", "class Base extends Object;\nenum EKind { K_A };\n"),
        ("", "class Kid extends Base;\n"),
    ]);
    let kid = own.class("Kid");
    let kind = own.declared("Base", Namespace::Type, "EKind");
    assert_eq!(
        project_refs::resolve_written(&own.project, kid, "EKind"),
        [Some(Resolved::Declaration(kind))]
    );
}

#[test]
fn what_cant_be_told_is_uncertain() {
    let world = build(&[
        ("", OBJECT),
        (
            "",
            "class Base extends Object;\nenum EMood { M_Calm, M_Mad };\n",
        ),
        (
            "",
            "class Kid extends Object;\n\
             var Base.EMood Mood;\n\
             function F(Object Other)\n\
             {\n\
             \x20   if (Mood == M_Calm) Other.Mood = 1;\n\
             }\n\
             defaultproperties\n\
             {\n\
             \x20   Mood=M_Calm\n\
             }\n",
        ),
    ]);
    let value = world
        .project
        .enum_values(world.declared("Base", Namespace::Type, "EMood"))
        .into_iter()
        .next()
        .unwrap();
    let calm = Declaration {
        class: world.class("Base"),
        symbol: value,
    };
    assert!(matches!(
        world.project.symbol(calm).kind,
        SymbolKind::EnumValue { .. }
    ));
    let (found, uncertain) = world.uses(Subject::Declaration(calm));
    // The only value of its name: the names written as it are it, in code
    // and in `defaultproperties`, whichever enum is expected.
    assert_eq!(found, ["Base:2:M_Calm", "Kid:5:M_Calm", "Kid:9:M_Calm"]);
    assert_eq!(uncertain, Vec::<String>::new());
    // With another enum's value of that name, they can't be told apart.
    let again = build(&[
        ("", OBJECT),
        ("", "class Base extends Object;\nenum EMood { M_Calm };\n"),
        ("", "class Other extends Object;\nenum EWish { M_Calm };\n"),
        (
            "",
            "class Kid extends Object;\nvar Base.EMood Mood;\nfunction F() { if (Mood == M_Calm) Mood = M_Calm; }\n",
        ),
    ]);
    let value = again
        .project
        .enum_values(again.declared("Base", Namespace::Type, "EMood"))[0];
    let calm = Declaration {
        class: again.class("Base"),
        symbol: value,
    };
    let (found, uncertain) = again.uses(Subject::Declaration(calm));
    assert_eq!(found, ["Base:2:M_Calm"]);
    assert_eq!(uncertain, ["Kid:3:M_Calm", "Kid:3:M_Calm"]);
    // `Other.Mood` is a member of something that has none: not told apart
    // from the variable's own use.
    let mood = world.declared("Kid", Namespace::Value, "Mood");
    let (found, uncertain) = world.uses(Subject::Declaration(mood));
    assert_eq!(found, ["Kid:2:Mood", "Kid:5:Mood", "Kid:9:Mood"]);
    assert_eq!(uncertain, ["Kid:5:Mood"]);
    let uses = project_refs::uses(&world.project, Subject::Declaration(mood));
    assert_eq!(uses.found[0].kind, UseKind::Declaration);
}

#[test]
fn a_local_and_an_argument() {
    let world = build(&[
        ("", OBJECT),
        (
            "",
            "class Base extends Object;\n\
             var int Count;\n\
             function F(int Count, int Other)\n\
             {\n\
             \x20   local int Total;\n\
             \x20   Total = Count + Other;\n\
             \x20   self.Count = Total;\n\
             }\n",
        ),
    ]);
    let base = world.class("Base");
    let table = world.project.table(base);
    let find = |name: &str| {
        table
            .iter()
            .find(|(_, s)| {
                s.name.as_str() == name && !matches!(s.kind, SymbolKind::Variable { .. })
            })
            .map(|(id, _)| Declaration {
                class: base,
                symbol: id,
            })
            .unwrap()
    };
    let (found, _) = world.uses(Subject::Declaration(find("Count")));
    assert_eq!(found, ["Base:3:Count", "Base:6:Count"]);
    let (found, _) = world.uses(Subject::Declaration(find("Total")));
    assert_eq!(found, ["Base:5:Total", "Base:6:Total", "Base:7:Total"]);
}

#[test]
fn states_structs_and_the_outer_class() {
    let world = build(&[
        ("", OBJECT),
        (
            "",
            "class Holder extends Object;\n\
             var int Held;\n\
             struct Wound { var int Depth; };\n\
             struct Deep extends Wound { var int More; };\n\
             state Idle {}\n\
             delegate OnX();\n\
             function Poke() {}\n",
        ),
        (
            "",
            "class Kid extends Holder;\n\
             state Busy extends Idle { ignores Poke; }\n\
             defaultproperties\n\
             {\n\
             \x20   OnX=Holder.Poke\n\
             }\n",
        ),
        (
            "",
            "class Inner extends Object within Holder;\n\
             function F() { Held = 1; }\n",
        ),
    ]);
    let holder = world.class("Holder");
    let wound = world.declared("Holder", Namespace::Type, "Wound");
    let (found, _) = world.uses(Subject::Declaration(wound));
    assert_eq!(found, ["Holder:3:Wound", "Holder:4:Wound"]);
    let idle = world.declared("Holder", Namespace::State, "Idle");
    let (found, _) = world.uses(Subject::Declaration(idle));
    assert_eq!(found, ["Holder:5:Idle", "Kid:2:Idle"]);
    let poke = world.declared("Holder", Namespace::Function, "Poke");
    let (found, _) = world.uses(Subject::Declaration(poke));
    assert_eq!(found, ["Holder:7:Poke", "Kid:2:Poke", "Kid:5:Poke"]);
    // A variable of the class a class is `within`.
    let held = world.declared("Holder", Namespace::Value, "Held");
    let (found, _) = world.uses(Subject::Declaration(held));
    assert_eq!(found, ["Holder:2:Held", "Inner:2:Held"]);
    // A subject's name, as declared.
    assert_eq!(
        project_refs::subject_name(&world.project, Subject::Class(holder)).as_str(),
        "Holder"
    );
    assert_eq!(
        project_refs::subject_name(&world.project, Subject::Declaration(held)).as_str(),
        "Held"
    );
}

const SHOP: &[(&str, &str)] = &[
    ("", OBJECT),
    (
        "",
        "class Shop extends Object;\n\
         var int Stock;\n\
         var native int Cached;\n\
         const Limit = 3;\n\
         struct Item { var int Price; };\n\
         var Item Best;\n\
         state Open {}\n\
         native function Hook();\n\
         function Sell() { Stock = Limit; Best.Price = 1; }\n",
    ),
    (
        "",
        "class Kiosk extends Shop;\n\
         var int Queue;\n\
         function Sell() { local int Stock2; Super.Sell(); Stock = 2; }\n\
         function Hook2() { local int Taken; Taken = Stock; }\n",
    ),
];

/// The subject at the first `needle` of `class`'s file, and its name.
fn at(
    world: &World,
    file: usize,
    class: &str,
    needle: &str,
    nth: usize,
) -> Option<(Subject, String)> {
    let source = &world.sources[file];
    let offset = source.match_indices(needle).nth(nth).unwrap().0;
    let found = project_refs::subject_at(&world.project, world.class(class), offset + 1)?;
    Some((found.0, source[found.1].to_string()))
}

#[test]
fn the_subject_at_an_offset() {
    let world = build(SHOP);
    let stock = Subject::Declaration(world.declared("Shop", Namespace::Value, "Stock"));
    // Its declaration, a use in its file, and an inherited use.
    assert_eq!(
        at(&world, 1, "Shop", "Stock", 0),
        Some((stock, "Stock".into()))
    );
    assert_eq!(
        at(&world, 1, "Shop", "Stock", 1),
        Some((stock, "Stock".into()))
    );
    assert_eq!(
        at(&world, 2, "Kiosk", "Stock =", 0),
        Some((stock, "Stock".into()))
    );
    // A member through a struct, and the class's own name.
    let price = world
        .project
        .lookup(world.class("Shop"), Namespace::Type, "Item");
    assert!(price.found().is_some());
    let (subject, name) = at(&world, 1, "Shop", "Price = 1", 0).unwrap();
    assert_eq!(name, "Price");
    assert!(matches!(subject, Subject::Declaration(_)));
    assert_eq!(
        at(&world, 2, "Kiosk", "Kiosk", 0),
        Some((Subject::Class(world.class("Kiosk")), "Kiosk".into()))
    );
    // A class written as a parent, and a type.
    assert_eq!(
        at(&world, 2, "Kiosk", "Shop", 0),
        Some((Subject::Class(world.class("Shop")), "Shop".into()))
    );
    // Just after a name is the name; whitespace and keywords aren't.
    let source = &world.sources[1];
    let after = source.find("Stock;").unwrap() + "Stock".len();
    assert!(project_refs::subject_at(&world.project, world.class("Shop"), after).is_some());
    assert!(project_refs::subject_at(&world.project, world.class("Shop"), 0).is_none());
    assert!(project_refs::subject_at(&world.project, world.class("Shop"), 5).is_none());
}

#[test]
fn checking_a_rename() {
    let world = build(SHOP);
    let check = |class: &str, namespace, name: &str, new: &str| {
        let subject = Subject::Declaration(world.declared(class, namespace, name));
        let uses = project_refs::uses(&world.project, subject);
        project_refs::check_rename(&world.project, subject, new, &uses)
    };
    let value = Namespace::Value;
    assert_eq!(check("Shop", value, "Stock", "Goods"), Ok(()));
    // The same name, in any case, only checks that it can be renamed.
    assert_eq!(check("Shop", value, "Stock", "STOCK"), Ok(()));
    assert_eq!(check("Shop", value, "Limit", "Cap"), Ok(()));
    assert_eq!(check("Shop", Namespace::State, "Open", "Closed"), Ok(()));
    assert_eq!(check("Shop", Namespace::Type, "Item", "Thing"), Ok(()));
    // Declared where it'd collide: in the class, in a subclass, in a parent.
    assert!(
        check("Shop", value, "Stock", "Cached")
            .unwrap_err()
            .contains("already declared")
    );
    assert!(
        check("Shop", value, "Stock", "Queue")
            .unwrap_err()
            .contains("in Kiosk")
    );
    assert!(
        check("Kiosk", value, "Queue", "Stock")
            .unwrap_err()
            .contains("in Shop")
    );
    // A variable and a function share their names.
    assert!(check("Shop", value, "Stock", "Sell").is_err());
    // A local the new name would be taken for, where the old is used.
    let error = check("Shop", value, "Stock", "Taken").unwrap_err();
    assert!(error.contains("where `Stock` is used"), "{error}");
    // Native names stay.
    assert!(
        check("Shop", value, "Cached", "Fresh")
            .unwrap_err()
            .contains("native")
    );
    assert!(
        check("Shop", Namespace::Function, "Hook", "Link")
            .unwrap_err()
            .contains("native")
    );
    // A function is renamed with its overrides: Kiosk's collides, too.
    assert!(check("Shop", Namespace::Function, "Sell", "Hook2").is_err());
    assert_eq!(check("Shop", Namespace::Function, "Sell", "Buy"), Ok(()));
    // A class is renamed too (see `checking_a_class_rename`), but not locals
    // and labels.
    let class = Subject::Class(world.class("Shop"));
    let uses = project_refs::uses(&world.project, class);
    assert!(project_refs::check_rename(&world.project, class, "Store", &uses).is_ok());
    let world = build(&[
        ("", OBJECT),
        (
            "",
            "class A;\nfunction F() { local int L; L = 1; }\nstate S { Begin: }\n",
        ),
    ]);
    let class = world.class("A");
    for name in ["L", "Begin"] {
        let (symbol, _) = (world.project.table(class).iter())
            .find(|(_, s)| s.name.as_str() == name)
            .unwrap();
        let subject = Subject::Declaration(Declaration { class, symbol });
        let uses = project_refs::uses(&world.project, subject);
        let error = project_refs::check_rename(&world.project, subject, "Z", &uses).unwrap_err();
        assert!(error.contains("isn't supported"), "{error}");
    }
}

#[test]
fn checking_a_class_rename() {
    let world = build(&[
        ("", OBJECT),
        (
            "",
            "class Shop extends Object;\nstruct Crate { var int N; };\n",
        ),
        ("", "class Kiosk extends Shop;\n"),
        ("", "class Fixed extends Object native;\n"),
    ]);
    let check = |class: &str, new: &str| {
        let subject = Subject::Class(world.class(class));
        let uses = project_refs::uses(&world.project, subject);
        project_refs::check_rename(&world.project, subject, new, &uses)
    };
    assert_eq!(check("Kiosk", "Stall"), Ok(()));
    assert_eq!(check("Kiosk", "KIOSK"), Ok(()));
    assert!(
        check("Kiosk", "Shop")
            .unwrap_err()
            .contains("already a class")
    );
    assert!(
        check("Kiosk", "Crate")
            .unwrap_err()
            .contains("struct or enum")
    );
    assert!(check("Fixed", "Free").unwrap_err().contains("native"));
}
