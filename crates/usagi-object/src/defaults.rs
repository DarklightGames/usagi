//! Classes' default properties, worked out through their superclasses
//! wherever each class was declared.
//!
//! The engine builds a class's defaults by copying its superclass's and
//! applying the class's own on top (`UClass::Serialize`, which calls
//! `UObject::InitClassDefaultObject` and then
//! `UStruct::SerializeTaggedProperties`). A compiled class stores its own
//! as the elements that differ from its superclass's; a class's source
//! gives them as its `defaultproperties`. Either way, a [`ClassSource`]
//! applies them, and [`Defaults`] does the rest.

use std::collections::HashMap;
use std::fmt::Debug;
use std::hash::Hash;
use std::sync::{Arc, RwLock};

use crate::types::{Layout, Type};
use crate::value::Values;

/// How many superclasses are followed before giving up, in case classes
/// extend each other in a loop.
pub const MAX_CHAIN: usize = 64;

/// Where classes come from: their layouts, superclasses and own defaults.
///
/// Every method says `None` when it can't tell (a class or a declaration
/// that couldn't be read), which makes the class's defaults unknown rather
/// than wrong.
pub trait ClassSource {
    /// What identifies a class.
    type Class: Clone + Eq + Hash + Debug;

    /// The class's layout: every property, inherited ones included.
    fn layout(&self, class: &Self::Class) -> Option<Arc<Layout>>;

    /// The class's superclass: `Some(None)` if it has none.
    fn parent(&self, class: &Self::Class) -> Option<Option<Self::Class>>;

    /// Applies the class's own defaults to `values`, which hold what it
    /// inherits.
    fn apply(&self, class: &Self::Class, values: &mut Values) -> Option<()>;
}

impl<S: ClassSource + ?Sized> ClassSource for &S {
    type Class = S::Class;

    fn layout(&self, class: &Self::Class) -> Option<Arc<Layout>> {
        (**self).layout(class)
    }

    fn parent(&self, class: &Self::Class) -> Option<Option<Self::Class>> {
        (**self).parent(class)
    }

    fn apply(&self, class: &Self::Class, values: &mut Values) -> Option<()> {
        (**self).apply(class, values)
    }
}

impl<S: ClassSource + ?Sized> ClassSource for Arc<S> {
    type Class = S::Class;

    fn layout(&self, class: &Self::Class) -> Option<Arc<Layout>> {
        (**self).layout(class)
    }

    fn parent(&self, class: &Self::Class) -> Option<Option<Self::Class>> {
        (**self).parent(class)
    }

    fn apply(&self, class: &Self::Class, values: &mut Values) -> Option<()> {
        (**self).apply(class, values)
    }
}

/// A [`ClassSource`] whose classes can be found by name, with what they
/// declare: a game's packages, where the classes a project's source extends
/// but doesn't have come from.
pub trait ClassLibrary: ClassSource {
    /// The class named `name` (`Actor`), or `Package.Class`.
    fn find_class(&self, name: &str) -> Option<Self::Class>;

    /// The struct or enum named `name`, declared in `class` or a superclass,
    /// as a property's type.
    fn find_type(&self, class: &Self::Class, name: &str) -> Option<Type>;

    /// The function named `name`, declared in `class` or a superclass, by
    /// the name it was declared with.
    fn find_function(&self, class: &Self::Class, name: &str) -> Option<String>;

    /// The value of the integer const named `name`, declared in `class` or a
    /// superclass.
    fn find_const(&self, class: &Self::Class, name: &str) -> Option<i64>;

    /// The class's path: `Package.Class`.
    fn class_path(&self, class: &Self::Class) -> String;
}

/// No classes: the [`ClassLibrary`] when there are no packages. It finds
/// nothing, so it's never asked about a class.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoLibrary;

impl ClassSource for NoLibrary {
    type Class = String;

    fn layout(&self, _: &String) -> Option<Arc<Layout>> {
        None
    }

    fn parent(&self, _: &String) -> Option<Option<String>> {
        None
    }

    fn apply(&self, _: &String, _: &mut Values) -> Option<()> {
        None
    }
}

impl ClassLibrary for NoLibrary {
    fn find_class(&self, _: &str) -> Option<String> {
        None
    }

    fn find_type(&self, _: &String, _: &str) -> Option<Type> {
        None
    }

    fn find_function(&self, _: &String, _: &str) -> Option<String> {
        None
    }

    fn find_const(&self, _: &String, _: &str) -> Option<i64> {
        None
    }

    fn class_path(&self, class: &String) -> String {
        class.clone()
    }
}

/// A class's defaults, worked out once and kept.
#[derive(Debug)]
struct Entry<C> {
    parent: Option<C>,
    values: Option<Arc<Values>>,
    /// The superclass's defaults it was worked out from.
    parent_values: Option<Arc<Values>>,
}

/// Classes' defaults from a [`ClassSource`], each worked out once and kept
/// until it's [forgotten](Defaults::forget). Safe to share between threads
/// if the source is.
#[derive(Debug)]
pub struct Defaults<S: ClassSource> {
    source: S,
    memo: RwLock<HashMap<S::Class, Entry<S::Class>>>,
}

impl<S: ClassSource> Defaults<S> {
    pub fn new(source: S) -> Defaults<S> {
        Defaults {
            source,
            memo: RwLock::new(HashMap::new()),
        }
    }

    pub fn source(&self) -> &S {
        &self.source
    }

    /// The class's defaults; `None` if they can't be known: it or a
    /// superclass couldn't be read, or the chain loops.
    pub fn of(&self, class: &S::Class) -> Option<Arc<Values>> {
        self.entry(class).0
    }

    /// The class's defaults and its superclass's (`None` for a class with no
    /// superclass): what's needed to tell what the class itself changes.
    /// `None` if they can't be known.
    pub fn with_parent(&self, class: &S::Class) -> Option<(Arc<Values>, Option<Arc<Values>>)> {
        let (values, parent) = self.entry(class);
        Some((values?, parent))
    }

    /// The class's defaults and the superclass's they were worked out from.
    fn entry(&self, class: &S::Class) -> (Option<Arc<Values>>, Option<Arc<Values>>) {
        if let Some(entry) = self.memo.read().expect("lock").get(class) {
            return (entry.values.clone(), entry.parent_values.clone());
        }
        // The classes up to the first whose defaults are known (or to the
        // top), nearest first.
        let mut chain = vec![class.clone()];
        let mut inherited: Option<Option<Arc<Values>>> = None;
        let mut parents = Vec::new();
        loop {
            let current = chain.last().expect("not empty").clone();
            let parent = self.source.parent(&current);
            parents.push(parent.clone().flatten());
            match parent {
                None => break,
                Some(None) => {
                    inherited = Some(None);
                    break;
                }
                Some(Some(parent)) => {
                    if let Some(entry) = self.memo.read().expect("lock").get(&parent) {
                        inherited = entry.values.clone().map(Some);
                        break;
                    }
                    if chain.len() >= MAX_CHAIN || chain.contains(&parent) {
                        break;
                    }
                    chain.push(parent);
                }
            }
        }
        // Then down from the top.
        let mut memo = self.memo.write().expect("lock");
        for (current, parent) in chain.into_iter().zip(parents).rev() {
            let parent_values = inherited.clone().flatten();
            let values = inherited.and_then(|parent_values| {
                let layout = self.source.layout(&current)?;
                let mut values = match parent_values {
                    Some(parent_values) => Values::inherit(layout, &parent_values),
                    None => Values::zero(layout),
                };
                self.source.apply(&current, &mut values)?;
                Some(Arc::new(values))
            });
            memo.insert(
                current,
                Entry {
                    parent,
                    values: values.clone(),
                    parent_values,
                },
            );
            inherited = values.map(Some);
        }
        let entry = memo.get(class).expect("just added");
        (entry.values.clone(), entry.parent_values.clone())
    }

    /// Forgets what was worked out for the class and every class that was
    /// worked out from it, after it changed.
    pub fn forget(&self, class: &S::Class) {
        let mut memo = self.memo.write().expect("lock");
        let mut gone = vec![class.clone()];
        while let Some(class) = gone.pop() {
            memo.remove(&class);
            gone.extend(
                memo.iter()
                    .filter(|(_, entry)| entry.parent.as_ref() == Some(&class))
                    .map(|(child, _)| child.clone()),
            );
        }
    }
}
