//! Working out classes' defaults through their superclasses.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use usagi_object::{ClassSource, Defaults, Layout, MAX_CHAIN, Property, Type, Value, Values};

/// Classes by name: a superclass (or none, or unknown), properties of their
/// own, and the values they set.
#[derive(Default)]
struct Classes {
    classes: Mutex<HashMap<String, Class>>,
    applied: AtomicUsize,
}

#[derive(Clone)]
struct Class {
    parent: Option<Option<String>>,
    own: Vec<&'static str>,
    sets: Vec<(&'static str, i32)>,
    /// Whether its layout or defaults can be read.
    readable_layout: bool,
    readable_defaults: bool,
}

impl Classes {
    fn add(
        &self,
        name: &str,
        parent: Option<&str>,
        own: &[&'static str],
        sets: &[(&'static str, i32)],
    ) {
        self.classes.lock().unwrap().insert(
            name.to_string(),
            Class {
                parent: Some(parent.map(str::to_string)),
                own: own.to_vec(),
                sets: sets.to_vec(),
                readable_layout: true,
                readable_defaults: true,
            },
        );
    }

    fn edit(&self, name: &str, edit: impl FnOnce(&mut Class)) {
        edit(self.classes.lock().unwrap().get_mut(name).unwrap());
    }

    fn class(&self, name: &str) -> Option<Class> {
        self.classes.lock().unwrap().get(name).cloned()
    }
}

impl ClassSource for Classes {
    type Class = String;

    fn layout(&self, class: &String) -> Option<Arc<Layout>> {
        let mut properties = Vec::new();
        let mut current = Some(class.clone());
        for _ in 0..MAX_CHAIN {
            let Some(name) = current else { break };
            let c = self.class(&name)?;
            if !c.readable_layout {
                return None;
            }
            properties.extend(c.own.iter().map(|own| Property {
                name: own.to_string(),
                array_dim: 1,
                flags: 0,
                has_category: false,
                ty: Type::Int,
            }));
            current = c.parent.flatten();
        }
        Some(Arc::new(Layout::new(class.clone(), properties)))
    }

    fn parent(&self, class: &String) -> Option<Option<String>> {
        self.class(class)?.parent
    }

    fn apply(&self, class: &String, values: &mut Values) -> Option<()> {
        self.applied.fetch_add(1, Ordering::SeqCst);
        let c = self.class(class)?;
        if !c.readable_defaults {
            return None;
        }
        for (name, value) in c.sets {
            let i = values.layout().find(name)?;
            values.set(i, 0, Value::Int(value));
        }
        Some(())
    }
}

fn int(
    defaults: &Defaults<impl ClassSource<Class = String>>,
    class: &str,
    name: &str,
) -> Option<i32> {
    match defaults.of(&class.to_string())?.find(name, 0)? {
        Value::Int(i) => Some(*i),
        _ => None,
    }
}

fn hierarchy() -> Classes {
    let classes = Classes::default();
    classes.add("Object", None, &["A"], &[]);
    classes.add("Actor", Some("Object"), &["B"], &[("A", 1), ("B", 2)]);
    classes.add("Pawn", Some("Actor"), &["C"], &[("C", 3)]);
    classes.add("xPawn", Some("Pawn"), &[], &[("B", 20)]);
    classes
}

#[test]
fn defaults_through_the_chain() {
    let defaults = Defaults::new(hierarchy());
    assert_eq!(int(&defaults, "xPawn", "A"), Some(1));
    assert_eq!(int(&defaults, "xPawn", "B"), Some(20));
    assert_eq!(int(&defaults, "xPawn", "C"), Some(3));
    assert_eq!(int(&defaults, "Pawn", "B"), Some(2));
    assert_eq!(int(&defaults, "Object", "A"), Some(0));
    // Each class's own were applied once, however many times asked.
    assert_eq!(defaults.source().applied.load(Ordering::SeqCst), 4);
    assert_eq!(int(&defaults, "xPawn", "B"), Some(20));
    assert_eq!(defaults.source().applied.load(Ordering::SeqCst), 4);
}

#[test]
fn defaults_with_the_parents() {
    let defaults = Defaults::new(hierarchy());
    let (pawn, actor) = defaults.with_parent(&"Pawn".to_string()).unwrap();
    assert_eq!(pawn.find("C", 0), Some(&Value::Int(3)));
    assert_eq!(actor.unwrap().find("B", 0), Some(&Value::Int(2)));
    let (_, none) = defaults.with_parent(&"Object".to_string()).unwrap();
    assert!(none.is_none());
    assert!(defaults.with_parent(&"Nope".to_string()).is_none());
}

#[test]
fn what_cant_be_read_is_unknown() {
    let classes = hierarchy();
    classes.add("Orphan", None, &[], &[]);
    classes.edit("Orphan", |c| c.parent = None);
    classes.add("Lost", Some("Orphan"), &[], &[]);
    classes.add("Missing", Some("Nowhere"), &[], &[]);
    classes.add("BadLayout", Some("Actor"), &[], &[]);
    classes.edit("BadLayout", |c| c.readable_layout = false);
    classes.add("BadDefaults", Some("Actor"), &[], &[]);
    classes.edit("BadDefaults", |c| c.readable_defaults = false);
    classes.add("BelowBad", Some("BadDefaults"), &[], &[]);
    classes.add("Loop1", Some("Loop2"), &[], &[]);
    classes.add("Loop2", Some("Loop1"), &[], &[]);
    let defaults = Defaults::new(&classes);
    for class in [
        "Orphan",
        "Lost",
        "Missing",
        "BadLayout",
        "BadDefaults",
        "BelowBad",
        "Loop1",
    ] {
        assert!(defaults.of(&class.to_string()).is_none(), "{}", class);
    }
    // Their parents are still known; asked again, a known parent is used.
    assert!(defaults.of(&"Actor".to_string()).is_some());
    assert!(defaults.with_parent(&"BelowBad".to_string()).is_none());
    // A parent whose defaults are known to be unknown.
    classes.add("BelowBad2", Some("BadDefaults"), &[], &[]);
    assert!(defaults.of(&"BelowBad2".to_string()).is_none());
}

#[test]
fn too_long_a_chain_is_unknown() {
    let classes = Classes::default();
    classes.add("C0", None, &[], &[]);
    for i in 1..=MAX_CHAIN + 1 {
        classes.add(&format!("C{}", i), Some(&format!("C{}", i - 1)), &[], &[]);
    }
    let defaults = Defaults::new(&classes);
    assert!(defaults.of(&format!("C{}", MAX_CHAIN + 1)).is_none());
    // Worked out from the top, it's known.
    let defaults = Defaults::new(&classes);
    for i in 0..=MAX_CHAIN + 1 {
        assert!(defaults.of(&format!("C{}", i)).is_some());
    }
}

#[test]
fn forgetting_a_class_forgets_its_subclasses() {
    let classes = Arc::new(hierarchy());
    let defaults = Defaults::new(Arc::clone(&classes));
    assert_eq!(int(&defaults, "xPawn", "B"), Some(20));
    classes.edit("Actor", |c| c.sets = vec![("B", 5), ("A", 9)]);
    classes.edit("xPawn", |c| c.sets = vec![]);
    // Still what was worked out.
    assert_eq!(int(&defaults, "xPawn", "A"), Some(1));
    defaults.forget(&"Actor".to_string());
    assert_eq!(int(&defaults, "xPawn", "A"), Some(9));
    assert_eq!(int(&defaults, "xPawn", "B"), Some(5));
    // Object wasn't forgotten.
    assert_eq!(classes.applied.load(Ordering::SeqCst), 4 + 3);
}

#[test]
fn no_library_finds_nothing() {
    use usagi_object::{ClassLibrary, NoLibrary};
    let library = NoLibrary;
    let class = "Engine.Actor".to_string();
    assert_eq!(library.find_class("Actor"), None);
    assert_eq!(library.layout(&class), None);
    assert_eq!(library.parent(&class), None);
    let mut values = Values::zero(Arc::new(Layout::new("X", vec![])));
    assert_eq!(library.apply(&class, &mut values), None);
    assert_eq!(library.find_type(&class, "Vector"), None);
    assert_eq!(library.find_function(&class, "Tick"), None);
    assert_eq!(library.find_const(&class, "MAX"), None);
    assert_eq!(library.class_path(&class), "Engine.Actor");
}
