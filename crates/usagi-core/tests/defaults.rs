// Tests for classes' defaults worked out from source.
use std::path::PathBuf;
use std::sync::Arc;

use usagi_core::defaults::{ClassRef, SourceClasses};
use usagi_core::{Origin, Project, parse_program};
use usagi_object::import::Applied;
use usagi_object::{
    CPF_CONFIG, CPF_EXPORT_OBJECT, CPF_GLOBAL_CONFIG, CPF_LOCALIZED, CPF_NATIVE, CPF_NO_EXPORT,
    CPF_TRANSIENT, ClassLibrary, ClassSource, Defaults, Enum, Layout, NoLibrary, ObjectPath,
    Property, Type, Value, Values, text,
};

/// A project of `(package, source)` files.
fn project(sources: &[(Option<&str>, &str)]) -> Project {
    let files = sources
        .iter()
        .enumerate()
        .map(|(i, (package, source))| {
            let origin = Origin {
                root: 0,
                package: package.map(str::to_string),
                path: PathBuf::from(format!("{:03}.uc", i)),
            };
            (origin, parse_program(source).unwrap().symbols)
        })
        .collect();
    Project::build(files)
}

/// A game's packages, with one class, `Engine.Actor`: `var int Health`,
/// whose default is 100, a struct `Vector`, a function `Touch` and a const
/// `SLOTS = 3`.
struct Packages;

fn actor_layout() -> Arc<Layout> {
    Arc::new(Layout::new(
        "Actor",
        vec![Property {
            name: "Health".to_string(),
            array_dim: 1,
            flags: 0,
            has_category: true,
            ty: Type::Int,
        }],
    ))
}

impl ClassSource for Packages {
    type Class = String;

    fn layout(&self, class: &String) -> Option<Arc<Layout>> {
        (class != "Engine.Broken").then(actor_layout)
    }

    fn parent(&self, class: &String) -> Option<Option<String>> {
        (class != "Engine.Broken").then_some(None)
    }

    fn apply(&self, _: &String, values: &mut Values) -> Option<()> {
        values.set(0, 0, Value::Int(100));
        Some(())
    }
}

impl ClassLibrary for Packages {
    fn find_class(&self, name: &str) -> Option<String> {
        if name.eq_ignore_ascii_case("Broken") {
            return Some("Engine.Broken".to_string());
        }
        ["Actor", "Engine.Actor"]
            .iter()
            .any(|n| n.eq_ignore_ascii_case(name))
            .then(|| "Engine.Actor".to_string())
    }

    fn find_type(&self, _: &String, name: &str) -> Option<Type> {
        name.eq_ignore_ascii_case("Vector").then(|| {
            Type::Struct(Arc::new(Layout::new(
                "Vector",
                vec![Property {
                    name: "X".to_string(),
                    array_dim: 1,
                    flags: 0,
                    has_category: false,
                    ty: Type::Float,
                }],
            )))
        })
    }

    fn find_function(&self, _: &String, name: &str) -> Option<String> {
        name.eq_ignore_ascii_case("Touch")
            .then(|| "Touch".to_string())
    }

    fn find_const(&self, _: &String, name: &str) -> Option<i64> {
        name.eq_ignore_ascii_case("SLOTS").then_some(3)
    }

    fn class_path(&self, class: &String) -> String {
        class.clone()
    }
}

const OBJECT: &str = "class Object;
const LIMIT = 2;
const NAME_LIKE = 'x';
enum EMode { MODE_Off, MODE_On };
struct Vector { var float X, Y, Z; };
struct Plane extends Vector { var float W; };
struct Odd extends EMode { var int A; };
struct Selfish { var Selfish Inner; };
struct Negative { var int A[-1]; };
var int Flags;
";

fn class_named(p: &Project, name: &str) -> usagi_core::ClassId {
    p.class(name).unwrap()
}

fn property<'l>(layout: &'l Layout, name: &str) -> &'l Property {
    &layout.properties()[layout.find(name).unwrap()]
}

#[test]
fn layouts_from_declarations() {
    let p = project(&[
        (Some("Core"), OBJECT),
        (
            Some("Engine"),
            "class Thing extends Object;
var() config int A;
var globalconfig localized transient native noexport export string B;
var byte C[LIMIT];
var int D[4];
var array<float> E;
var class<Thing> F;
var Thing G;
var EMode H;
var Plane I;
var pointer J;
var Odd K;
var Selfish L;
var bool M;
var name N;
var const Negative P;
delegate OnClick();
function NotAProperty();
",
        ),
    ]);
    let classes = SourceClasses::new(&p, &NoLibrary);
    let thing = class_named(&p, "Thing");
    let layout = classes.layout(&ClassRef::Source(thing)).unwrap();
    let names: Vec<&str> = layout
        .properties()
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "A",
            "B",
            "C",
            "D",
            "E",
            "F",
            "G",
            "H",
            "I",
            "J",
            "K",
            "L",
            "M",
            "N",
            "P",
            "__OnClick__Delegate",
            "Flags"
        ]
    );
    let a = property(&layout, "A");
    assert_eq!(
        (a.flags, a.has_category, &a.ty),
        (CPF_CONFIG, true, &Type::Int)
    );
    let b = property(&layout, "B");
    assert_eq!(
        b.flags,
        CPF_CONFIG
            | CPF_GLOBAL_CONFIG
            | CPF_LOCALIZED
            | CPF_TRANSIENT
            | CPF_NATIVE
            | CPF_NO_EXPORT
            | CPF_EXPORT_OBJECT
    );
    assert!(!b.has_category);
    assert_eq!(b.ty, Type::Str);
    assert_eq!(
        (property(&layout, "C").array_dim, &property(&layout, "C").ty),
        (2, &Type::Byte(None))
    );
    assert_eq!(property(&layout, "D").array_dim, 4);
    assert_eq!(
        property(&layout, "E").ty,
        Type::Array(Box::new(Type::Float))
    );
    assert_eq!(property(&layout, "F").ty, Type::Object);
    assert_eq!(property(&layout, "G").ty, Type::Object);
    assert_eq!(
        property(&layout, "H").ty,
        Type::Byte(Some(Arc::new(Enum {
            name: "EMode".to_string(),
            values: vec!["MODE_Off".to_string(), "MODE_On".to_string()],
        })))
    );
    let Type::Struct(plane) = &property(&layout, "I").ty else {
        panic!("a struct");
    };
    let members: Vec<&str> = plane.properties().iter().map(|p| p.name.as_str()).collect();
    assert_eq!(members, ["W", "X", "Y", "Z"]);
    assert_eq!(property(&layout, "J").ty, Type::Pointer);
    // A struct that extends what isn't a struct, or contains itself, has no
    // layout.
    assert_eq!(property(&layout, "K").ty, Type::Unknown);
    let Type::Struct(selfish) = &property(&layout, "L").ty else {
        panic!("a struct");
    };
    assert_eq!(selfish.properties()[0].ty, Type::Unknown);
    assert_eq!(property(&layout, "M").ty, Type::Bool);
    assert_eq!(property(&layout, "N").ty, Type::Name);
    // `const` makes no flag here; a member's size that isn't one makes no
    // layout.
    assert_eq!(
        (property(&layout, "P").flags, &property(&layout, "P").ty),
        (0, &Type::Unknown)
    );
    assert_eq!(property(&layout, "__OnClick__Delegate").ty, Type::Delegate);
    // Asked again, from what was kept.
    assert_eq!(classes.layout(&ClassRef::Source(thing)), Some(layout));
}

#[test]
fn array_sizes_from_parents_consts() {
    let p = project(&[
        (Some("Core"), OBJECT),
        (
            Some("Engine"),
            "class Sized extends Object;\nvar int A[LIMIT];\n",
        ),
        (
            Some("Engine"),
            "class BadSize extends Object;\nvar int A[NAME_LIKE];\n",
        ),
        (
            Some("Engine"),
            "class NoSize extends Object;\nvar int A[NOWHERE];\n",
        ),
        (
            Some("Engine"),
            "class Negative extends Object;\nvar int A[-1];\n",
        ),
        (Some("Engine"), "class BelowNegative extends Negative;\n"),
        (
            Some("Engine"),
            "class Lib extends Actor;\nvar int A[SLOTS];\nvar int B[NOPE];\n",
        ),
    ]);
    let classes = SourceClasses::new(&p, &NoLibrary);
    let layout = |name| classes.layout(&ClassRef::Source(class_named(&p, name)));
    assert_eq!(layout("Sized").unwrap().properties()[0].array_dim, 2);
    assert!(layout("BadSize").is_none());
    assert!(layout("NoSize").is_none());
    assert!(layout("Negative").is_none());
    assert!(layout("BelowNegative").is_none());
    // A parent in the packages: its const is theirs, if it has it.
    let with_packages = SourceClasses::new(&p, &Packages);
    assert!(
        with_packages
            .layout(&ClassRef::Source(class_named(&p, "Lib")))
            .is_none()
    );
    let p = project(&[(
        Some("Engine"),
        "class Lib extends Actor;\nvar int A[SLOTS];\n",
    )]);
    let with_packages = SourceClasses::new(&p, &Packages);
    let lib = with_packages
        .layout(&ClassRef::Source(class_named(&p, "Lib")))
        .unwrap();
    assert_eq!(lib.properties()[0].array_dim, 3);
    // Without packages, a const nobody has.
    let without = SourceClasses::new(&p, &NoLibrary);
    assert!(
        without
            .layout(&ClassRef::Source(class_named(&p, "Lib")))
            .is_none()
    );
}

#[test]
fn parents_in_the_packages() {
    let p = project(&[
        (
            Some("MyMod"),
            "class Mine extends Actor;
var Vector V;
var Actor.Vector Q;
var Actor Other;
var Mystery M;
var Actor.Mystery N;
var Nowhere.Thing O;
defaultproperties
{
    V=(X=2)
    OnTouch=Touch
}",
        ),
        (Some("MyMod"), "class Lost extends Missing;\n"),
        (
            Some("MyMod"),
            "class Loop1 extends Loop2;\nvar Mystery M;\n",
        ),
        (Some("MyMod"), "class Shaky extends Broken;\n"),
        (Some("MyMod"), "class Loop2 extends Loop1;\n"),
    ]);
    let classes = SourceClasses::new(&p, &Packages);
    let mine = ClassRef::Source(class_named(&p, "Mine"));
    let actor = ClassRef::Library("Engine.Actor".to_string());
    assert_eq!(classes.parent(&mine), Some(Some(actor.clone())));
    assert_eq!(classes.parent(&actor), Some(None));
    assert_eq!(
        classes.parent(&ClassRef::Source(class_named(&p, "Lost"))),
        None
    );
    assert_eq!(
        classes.parent(&ClassRef::Source(class_named(&p, "Loop1"))),
        None
    );
    let layout = classes.layout(&mine).unwrap();
    assert!(matches!(property(&layout, "V").ty, Type::Struct(_)));
    assert!(matches!(property(&layout, "Q").ty, Type::Struct(_)));
    assert_eq!(property(&layout, "Other").ty, Type::Object);
    assert_eq!(property(&layout, "M").ty, Type::Unknown);
    assert_eq!(property(&layout, "N").ty, Type::Unknown);
    assert_eq!(property(&layout, "O").ty, Type::Unknown);
    assert_eq!(property(&layout, "Health").ty, Type::Int);
    assert_eq!(classes.layout(&actor), Some(actor_layout()));
    assert!(
        classes
            .layout(&ClassRef::Source(class_named(&p, "Lost")))
            .is_none()
    );
    assert!(
        classes
            .layout(&ClassRef::Source(class_named(&p, "Loop1")))
            .is_none()
    );
    // A packages' class that can't be read.
    let shaky = ClassRef::Source(class_named(&p, "Shaky"));
    assert!(classes.layout(&shaky).is_none());
    assert_eq!(
        classes.parent(&ClassRef::Library("Engine.Broken".to_string())),
        None
    );
    // Defaults through the packages' class.
    let defaults = Defaults::new(&classes);
    let values = defaults.of(&mine).unwrap();
    assert_eq!(values.find("Health", 0), Some(&Value::Int(100)));
    assert_eq!(
        text::export_value(
            &property(&layout, "V").ty,
            values.find("V", 0).unwrap(),
            None,
            text::Flags::default()
        ),
        "(X=2.000000)"
    );
    // A packages' class's own defaults.
    let mut own = Values::zero(actor_layout());
    assert_eq!(classes.apply(&actor, &mut own), Some(()));
    // Without packages, a parent that isn't in the project is unknown.
    let alone = SourceClasses::new(&p, &NoLibrary);
    assert!(Defaults::new(&alone).of(&mine).is_none());
}

#[test]
fn delegates_and_objects_in_defaultproperties() {
    let p = project(&[
        (Some("Core"), OBJECT),
        (
            Some("Engine"),
            "class Base extends Object;
var Object Sub, Again, Named, Elsewhere, Mystery, Short;
var class<Object> Kind, Lib, Path, Gone;
delegate OnDone();
function Finish();
defaultproperties
{
    Begin Object Class=Helper Name=MyHelper
    End Object
    Sub=MyHelper
    Again=Helper'Base.MyHelper'
    Named=Texture'Pkg.Group.Brick'
    Elsewhere=Pkg.Thing
    Mystery=Brick
    Short=Texture'Engine.MyHelper'
    Kind=class'Base'
    Lib=class'Actor'
    Path=class'Far.Away'
    Gone=class'Missing'
    OnDone=Finish
}",
        ),
        (
            Some("Engine"),
            "class Child extends Base;
delegate OnLater();
defaultproperties
{
    Sub=MyHelper
    OnDone=Missing
    OnLater=Base.Finish
}",
        ),
        (
            None,
            "class Loose extends Base;
var Object Mine;
defaultproperties
{
    Begin Object Class=Helper Name=Here
    End Object
    Mine=Here
    Sub=Loose.Here
    OnDone=Finish
}",
        ),
        (
            Some("Engine"),
            "class Mod extends Actor;\ndelegate OnHit();\ndefaultproperties\n{\n    OnHit=Touch\n}",
        ),
        (
            Some("Engine"),
            "class Mod2 extends Actor;\ndelegate OnHit();\ndefaultproperties\n{\n    OnHit=Nope\n}",
        ),
    ]);
    let classes = SourceClasses::new(&p, &Packages);
    let defaults = Defaults::new(&classes);
    let base = defaults
        .of(&ClassRef::Source(class_named(&p, "Base")))
        .unwrap();
    let object = |class: &str, path: &str| Value::Object(Some(ObjectPath::new(class, path)));
    assert_eq!(
        base.find("Sub", 0),
        Some(&object("Helper", "Engine.Base.MyHelper"))
    );
    assert_eq!(
        base.find("Again", 0),
        Some(&object("Helper", "Engine.Base.MyHelper"))
    );
    assert_eq!(
        base.find("Named", 0),
        Some(&object("Texture", "Pkg.Group.Brick"))
    );
    assert_eq!(
        base.find("Elsewhere", 0),
        Some(&object("Object", "Pkg.Thing"))
    );
    assert_eq!(base.find("Mystery", 0), Some(&Value::Unknown));
    // A package's name before a subobject's: which one isn't known.
    assert_eq!(base.find("Short", 0), Some(&Value::Unknown));
    assert_eq!(base.find("Kind", 0), Some(&object("Class", "Engine.Base")));
    assert_eq!(base.find("Lib", 0), Some(&object("Class", "Engine.Actor")));
    assert_eq!(base.find("Path", 0), Some(&object("Class", "Far.Away")));
    assert_eq!(base.find("Gone", 0), Some(&Value::Unknown));
    let done = Value::Delegate {
        object: Some(ObjectPath::new("Class", "Engine.Base")),
        function: "Finish".to_string(),
    };
    assert_eq!(base.find("__OnDone__Delegate", 0), Some(&done));
    let child = defaults
        .of(&ClassRef::Source(class_named(&p, "Child")))
        .unwrap();
    // A parent's subobject, by its name.
    assert_eq!(
        child.find("Sub", 0),
        Some(&object("Helper", "Engine.Base.MyHelper"))
    );
    // A function the class doesn't have; another class's.
    assert_eq!(
        child.find("__OnDone__Delegate", 0),
        Some(&Value::zero(&Type::Delegate))
    );
    assert_eq!(child.find("__OnLater__Delegate", 0), Some(&Value::Unknown));
    // A class whose package isn't known.
    let loose = defaults
        .of(&ClassRef::Source(class_named(&p, "Loose")))
        .unwrap();
    assert_eq!(loose.find("Mine", 0), Some(&Value::Unknown));
    assert_eq!(loose.find("Sub", 0), Some(&Value::Unknown));
    assert_eq!(loose.find("__OnDone__Delegate", 0), Some(&Value::Unknown));
    // A function in the packages' parent.
    let m = defaults
        .of(&ClassRef::Source(class_named(&p, "Mod")))
        .unwrap();
    assert_eq!(
        m.find("__OnHit__Delegate", 0),
        Some(&Value::Delegate {
            object: Some(ObjectPath::new("Class", "Engine.Mod")),
            function: "Touch".to_string(),
        })
    );
    let m2 = defaults
        .of(&ClassRef::Source(class_named(&p, "Mod2")))
        .unwrap();
    assert_eq!(
        m2.find("__OnHit__Delegate", 0),
        Some(&Value::zero(&Type::Delegate))
    );
    // Without packages, a parent's function can't be known.
    let alone = SourceClasses::new(&p, &NoLibrary);
    let mod_class = class_named(&p, "Mod");
    let mut values = Values::zero(Arc::new(Layout::new(
        "Mod",
        vec![Property {
            name: "__OnHit__Delegate".to_string(),
            array_dim: 1,
            flags: 0,
            has_category: false,
            ty: Type::Delegate,
        }],
    )));
    alone.import(mod_class, &mut values, None);
    assert_eq!(values.find("__OnHit__Delegate", 0), Some(&Value::Unknown));
}

#[test]
fn importing_some_of_the_lines() {
    let p = project(&[(
        Some("Core"),
        "class Object;\nvar int A, B;\ndefaultproperties\n{\n    A=1\n    B=2\n    C=3\n}",
    )]);
    let classes = SourceClasses::new(&p, &NoLibrary);
    let object = class_named(&p, "Object");
    let layout = classes.layout(&ClassRef::Source(object)).unwrap();
    let mut values = Values::zero(Arc::clone(&layout));
    assert_eq!(
        classes.import(object, &mut values, None),
        [Applied::Property(0), Applied::Property(1), Applied::Unknown]
    );
    let mut values = Values::zero(layout);
    assert_eq!(
        classes.import(object, &mut values, Some(&[1])),
        [Applied::Property(1)]
    );
    assert_eq!(values.find("A", 0), Some(&Value::Int(0)));
    assert_eq!(values.find("B", 0), Some(&Value::Int(2)));
    assert_eq!(classes.default_properties(object).assignments.len(), 3);
    assert_eq!(classes.project().len(), 1);
    // A class with no `defaultproperties`.
    let p = project(&[(None, "class Bare;\n")]);
    let classes = SourceClasses::new(&p, &NoLibrary);
    assert!(
        classes
            .default_properties(class_named(&p, "Bare"))
            .assignments
            .is_empty()
    );
}
