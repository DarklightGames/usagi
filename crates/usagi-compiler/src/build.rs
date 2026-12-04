//! Building a package from source: the objects UCC makes for each class
//! (`UnScrCom.cpp`'s first pass) written as exports with
//! [`PackageEditor`].
//!
//! A class's declarations are looked up in compiled packages, so the
//! package being built is registered with [`Packages`] as it grows: a class
//! is added, the package is written and read back, and the classes after it
//! can extend it and name its structs, as UCC finds them in the objects it
//! has made. What an export refers to by index is fixed once it's added, so
//! each record is kept in a [`Slot`] that is filled in when what it refers
//! to exists (a class's children, the next field in a list).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use usagi_core::ast::{Program, ProgramStatement, Type};
use usagi_pkg::archive::{FString, NameRef, Saver, Serialize};
use usagi_pkg::{
    Class, Const, Enum, Field as PkgField, Guid, ObjectFlags, ObjectRef, Package, PackageEditor,
    Packages, PropertyDecl, PropertyKind, Scope, State, Struct, TextBuffer, write_properties,
};

use crate::declare::{
    CPF_AUTOMATED, CPF_EDIT_INLINE, CPF_EXPORT_OBJECT, CPF_NATIVE, ParentClass, VarType,
    VariableHeader, class_header, const_header, enum_tags, struct_has_flag, struct_header,
    struct_parent, type_has_flag, variable_headers,
};
use crate::env::{Env, Field};
use crate::{Result, bail};

/// `RF_Public | RF_LoadForClient | RF_LoadForServer | RF_LoadForEdit`
/// (`Core/Inc/UnObjBas.h`): the flags of most things a class declares.
const OBJECT_FLAGS: u32 = 0x0007_0004;
/// `RF_Final`: set for a private variable, which isn't public.
const RF_FINAL: u32 = 0x0000_0080;
/// `RF_Protected`.
const RF_PROTECTED: u32 = 0x0000_0800;
/// `RF_Public`.
const RF_PUBLIC: u32 = 0x0000_0004;
/// `RF_Native`.
const RF_NATIVE: u32 = 0x0400_0000;
/// A class: `RF_Public | RF_Standalone | RF_LoadFor*`.
const CLASS_OBJECT_FLAGS: u32 = 0x000F_0004;
/// The `ScriptText` of a class.
const TEXT_OBJECT_FLAGS: u32 = 0x0034_0000;
/// `CPF_NeedCtorLink`.
const CPF_NEED_CTOR_LINK: u32 = 0x0040_0000;

/// A class's source, parsed.
pub struct Source {
    pub text: String,
    pub program: Program,
}

/// A record that's written when the package is, and can be changed until
/// then.
struct Slot<T>(Arc<Mutex<T>>);

impl<T> Clone for Slot<T> {
    fn clone(&self) -> Self {
        Slot(Arc::clone(&self.0))
    }
}

impl<T> Slot<T> {
    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        f(&mut self.0.lock().expect("lock"))
    }
}

/// A record with a `UField`'s link to the next field.
trait Linked {
    fn field(&mut self) -> &mut PkgField;
}

impl Linked for PropertyDecl {
    fn field(&mut self) -> &mut PkgField {
        &mut self.field
    }
}
impl Linked for Struct {
    fn field(&mut self) -> &mut PkgField {
        &mut self.field
    }
}
impl Linked for Enum {
    fn field(&mut self) -> &mut PkgField {
        &mut self.field
    }
}
impl Linked for Const {
    fn field(&mut self) -> &mut PkgField {
        &mut self.field
    }
}

/// A field that's been added: where it is, and how to set the field after
/// it.
#[derive(Clone)]
struct Added {
    object: ObjectRef,
    /// Whether it's a property (the first variable of a struct goes first;
    /// the rest follow the last one).
    property: bool,
    set_next: Arc<dyn Fn(ObjectRef) + Send + Sync>,
}

/// Makes the fields of a list follow one another.
fn chain(list: &[Added]) {
    for pair in list.windows(2) {
        (pair[0].set_next)(pair[1].object);
    }
}

/// What a class's building keeps until its record is filled in.
struct ClassObjects {
    object: ObjectRef,
    record: Slot<Class>,
}

/// The package being built.
pub struct Builder<'a> {
    packages: Arc<Packages>,
    name: String,
    editor: PackageEditor,
    /// The package's objects by lowercase path.
    paths: HashMap<String, ObjectRef>,
    /// Whether what's in the editor is what `packages` has for the package.
    synced: bool,
    /// The packages classes are looked for in, besides this one.
    visible: Vec<String>,
    classes: HashMap<String, ClassObjects>,
    /// The classes whose declarations haven't been made yet, by lowercase
    /// name.
    todo: HashMap<String, (&'a Source, ObjectRef, Slot<Class>)>,
    /// The paths of the objects of other packages, by package: lowercase
    /// path to the export's index.
    others: HashMap<String, Arc<HashMap<String, usize>>>,
}

impl<'a> Builder<'a> {
    /// Starts a package named `name` in the format of the game's own: its
    /// file tag and versions are `Core`'s. `visible` lists the packages its
    /// classes may name, those compiled before it.
    pub fn new(packages: Arc<Packages>, name: &str, visible: Vec<String>) -> Result<Builder<'a>> {
        let core = match packages.get("Core") {
            Some(core) => core,
            None => bail!("There's no Core package to take the file format from"),
        };
        let summary = &core.summary;
        let editor = PackageEditor::create(
            name,
            summary.tag,
            summary.version(),
            summary.licensee_version(),
        )
        .map_err(|e| crate::CompileError(e.to_string()))?;
        Ok(Builder {
            packages,
            name: name.to_string(),
            editor,
            paths: HashMap::new(),
            synced: false,
            visible,
            classes: HashMap::new(),
            todo: HashMap::new(),
            others: HashMap::new(),
        })
    }

    /// The package, as the editor has it.
    pub fn editor(&self) -> &PackageEditor {
        &self.editor
    }

    /// Builds the package: each class's objects, a class after the one it
    /// extends.
    pub fn build(mut self, sources: &'a [Source]) -> Result<PackageEditor> {
        // The classes are all there before what they declare is, as UCC's
        // objects are, so that a class can name any other.
        let mut stubs = Vec::new();
        let mut pending: Vec<&'a Source> = sources.iter().collect();
        while !pending.is_empty() {
            let before = pending.len();
            let mut rest = Vec::new();
            for source in pending {
                let parent = parent_name(source);
                let waits = parent.as_ref().is_some_and(|p| {
                    !self.classes.contains_key(&p.to_lowercase()) && sources_named(sources, p)
                });
                if waits {
                    rest.push(source);
                } else {
                    stubs.push((source, self.stub(source)?));
                }
            }
            if rest.len() == before {
                bail!("Classes extend each other in a circle");
            }
            pending = rest;
        }
        for (source, (object, record)) in &stubs {
            if let Some(name) = class_name_of(source) {
                self.todo
                    .insert(name.to_lowercase(), (*source, *object, record.clone()));
            }
        }
        for (source, _) in &stubs {
            let Some(name) = class_name_of(source) else {
                continue;
            };
            // It may have been declared already, for another class.
            if let Some((source, object, record)) = self.todo.remove(&name.to_lowercase()) {
                self.declarations(source, object, &record)?;
            }
        }
        Ok(self.editor)
    }

    fn env(&mut self) -> Result<Env> {
        self.sync()?;
        Ok(Env::with_visible(
            Arc::clone(&self.packages),
            self.visible.clone(),
        ))
    }

    /// Makes `packages` have the package as it is.
    fn sync(&mut self) -> Result<()> {
        if self.synced {
            return Ok(());
        }
        let bytes = self
            .editor
            .to_bytes(&self.packages)
            .map_err(|e| crate::CompileError(format!("can't write {}: {e}", self.name)))?;
        let mut package = Package::from_bytes(&bytes)
            .map_err(|e| crate::CompileError(format!("can't read {}: {e}", self.name)))?;
        package.name = self.name.clone();
        self.packages.add(package);
        self.synced = true;
        Ok(())
    }

    /// An export: its record is serialized when the package is written,
    /// after what the object's tagged properties are.
    fn add<T: Serialize + Clone + Send + 'static>(
        &mut self,
        class: ObjectRef,
        outer: ObjectRef,
        name: &str,
        flags: u32,
        record: T,
        tail: Vec<u8>,
    ) -> Result<(ObjectRef, Slot<T>)> {
        // A class's record starts its data: its defaults follow it, as
        // `tail`. Everything else has its (empty) tagged properties first.
        let none = if class == ObjectRef::Null {
            Vec::new()
        } else {
            self.none()?
        };
        let (version, licensee) = (
            self.editor.summary.version(),
            self.editor.summary.licensee_version(),
        );
        let slot = Slot(Arc::new(Mutex::new(record)));
        let kept = slot.clone();
        let object = self
            .editor
            .add(class, outer, name, ObjectFlags(flags), move |offset| {
                let mut saver = Saver::new(version, licensee).at(offset + none.len());
                kept.with(|r| r.clone().serialize(&mut saver))?;
                let mut data = none.clone();
                data.extend(saver.into_bytes());
                data.extend(tail.iter());
                Ok(data)
            });
        self.synced = false;
        let path = self.editor_path(object);
        self.paths.insert(path.to_lowercase(), object);
        Ok((object, slot))
    }

    fn editor_path(&self, object: ObjectRef) -> String {
        let ObjectRef::Export(i) = object else {
            return String::new();
        };
        let exports = self.editor.exports();
        let mut parts = Vec::new();
        let mut at = ObjectRef::Export(i);
        while let ObjectRef::Export(i) = at {
            let export = &exports[i];
            parts.push(self.editor.names()[export.object_name].name.clone());
            at = export.outer;
        }
        parts.push(self.name.clone());
        parts.reverse();
        parts.join(".")
    }

    /// The tagged properties of an object with none.
    fn none(&mut self) -> Result<Vec<u8>> {
        write_properties(&[], &mut self.editor)
            .map_err(|e| crate::CompileError(format!("can't write properties: {e}")))
    }

    /// Adds a field with `Linked` and tracks how to set its next.
    fn add_field<T: Serialize + Linked + Clone + Send + 'static>(
        &mut self,
        class: ObjectRef,
        outer: ObjectRef,
        name: &str,
        flags: u32,
        record: T,
    ) -> Result<(Added, Slot<T>)> {
        let (object, slot) = self.add(class, outer, name, flags, record, Vec::new())?;
        let setter = slot.clone();
        let added = Added {
            object,
            property: false,
            set_next: Arc::new(move |next| setter.with(|r| r.field().next = next)),
        };
        Ok((added, slot))
    }

    /// The reference to the object at `path`: an export of this package, or
    /// an import of another's.
    fn object(&mut self, path: &str) -> Result<ObjectRef> {
        let lower = path.to_lowercase();
        if let Some(found) = self.paths.get(&lower) {
            return Ok(*found);
        }
        let mut segments = path.split('.');
        let package = segments.next().unwrap_or(path);
        if package.eq_ignore_ascii_case(&self.name) {
            bail!("There's no object '{path}' in the package yet");
        }
        let index = self.index_of(package)?;
        let mut outer = self
            .editor
            .import("Core", "Package", ObjectRef::Null, package)
            .map_err(|e| crate::CompileError(e.to_string()))?;
        let mut so_far = package.to_string();
        for segment in segments {
            so_far = format!("{so_far}.{segment}");
            let (class_package, class_name) = match index.get(&so_far.to_lowercase()) {
                Some(&export) => class_of(&self.packages, package, export),
                None => ("Core".to_string(), "Class".to_string()),
            };
            outer = self
                .editor
                .import(&class_package, &class_name, outer, segment)
                .map_err(|e| crate::CompileError(e.to_string()))?;
        }
        Ok(outer)
    }

    /// The objects of a package of the game, by path.
    fn index_of(&mut self, package: &str) -> Result<Arc<HashMap<String, usize>>> {
        let key = package.to_lowercase();
        if let Some(found) = self.others.get(&key) {
            return Ok(Arc::clone(found));
        }
        let Some(loaded) = self.packages.get(package) else {
            bail!("There's no package '{package}'");
        };
        let mut map = HashMap::new();
        for i in 0..loaded.exports().len() {
            if let Some(path) = loaded.full_path(ObjectRef::Export(i)) {
                map.insert(path.to_lowercase(), i);
            }
        }
        let map = Arc::new(map);
        self.others.insert(key, Arc::clone(&map));
        Ok(map)
    }

    /// A name's reference.
    fn name_ref(&mut self, name: &str) -> NameRef {
        NameRef(self.editor.name(name) as i32)
    }

    fn core(&mut self, name: &str) -> Result<ObjectRef> {
        self.object(&format!("Core.{name}"))
    }

    /// The class named `name`, in this package or those it can see.
    fn find_class(&self, name: &str) -> Option<Scope> {
        let mut found = self.packages.class_scope(&format!("{}.{name}", self.name));
        for package in &self.visible {
            if let Some(scope) = self.packages.class_scope(&format!("{package}.{name}")) {
                found = Some(scope);
            }
        }
        found
    }

    /// A class's objects.
    fn stub(&mut self, source: &Source) -> Result<(ObjectRef, Slot<Class>)> {
        let declaration = source
            .program
            .statements
            .iter()
            .find_map(|s| match &s.data {
                ProgramStatement::ClassDeclaration(c) => Some(c),
                _ => None,
            });
        let Some(declaration) = declaration else {
            bail!("There's no class declaration");
        };
        let class_name = declaration.data.name.string.clone();
        let parent = declaration
            .data
            .parent_class
            .as_ref()
            .map(|p| p.string.clone());
        let parent_scope = match &parent {
            Some(p) => match self.find_class(p) {
                Some(scope) => Some(scope),
                None => bail!("Class '{p}' not found"),
            },
            None => None,
        };
        // The class, with only what its place in the hierarchy says, so
        // that what's looked up from it can be.
        let super_ref = match &parent_scope {
            Some(scope) => {
                let path = format!(
                    "{}.{}",
                    scope.package.name,
                    parent.clone().unwrap_or_default()
                );
                let object_path = {
                    let export = &scope.package.exports()[scope.export];
                    format!(
                        "{}.{}",
                        scope.package.name,
                        scope.package.name(export.object_name)
                    )
                };
                let _ = path;
                self.object(&object_path)?
            }
            None => ObjectRef::Null,
        };
        let imports = {
            let mut names = vec![self.name.clone()];
            let mut current = parent_scope.clone();
            while let Some(scope) = current {
                names.push(scope.package.name.clone());
                if let Ok((record, _)) = scope.package.class(scope.export) {
                    for n in record.package_imports {
                        names.push(scope.package.name(n.0 as usize).to_string());
                    }
                }
                current = self.packages.superclass(&scope).flatten();
            }
            let mut seen: Vec<String> = Vec::new();
            for n in names {
                if !seen.iter().any(|s| s.eq_ignore_ascii_case(&n)) {
                    seen.push(n);
                }
            }
            seen
        };
        let package_imports: Vec<NameRef> = imports.iter().map(|n| self.name_ref(n)).collect();
        let friendly = self.name_ref(&class_name);
        let none = self.none()?;
        let (object, record) = self.add(
            ObjectRef::Null,
            ObjectRef::Null,
            &class_name,
            CLASS_OBJECT_FLAGS,
            Class {
                state: State {
                    structure: Struct {
                        field: PkgField {
                            super_field: super_ref,
                            next: ObjectRef::Null,
                        },
                        friendly_name: friendly,
                        struct_flags: Some(0),
                        line: -1,
                        text_pos: -1,
                        ..Struct::default()
                    },
                    ignore_mask: u64::MAX,
                    label_table_offset: 0xFFFF,
                    ..State::default()
                },
                package_imports,
                within: Some(ObjectRef::Null),
                config_name: Some(NameRef(0)),
                hide_categories: Some(Vec::new()),
                ..Class::default()
            },
            none,
        )?;
        self.editor
            .set_super_struct(object, super_ref)
            .map_err(|e| crate::CompileError(e.to_string()))?;
        self.classes.insert(
            class_name.to_lowercase(),
            ClassObjects {
                object,
                record: record.clone(),
            },
        );
        // Its text.
        let imported = crate::import::class_text(&source.text);
        let text_class = self.core("TextBuffer")?;
        let (text_object, _) = self.add(
            text_class,
            object,
            "ScriptText",
            TEXT_OBJECT_FLAGS,
            TextBuffer {
                pos: 0,
                top: 0,
                text: fstring(&imported.script_text),
            },
            Vec::new(),
        )?;
        record.with(|c| c.state.structure.script_text = text_object);

        Ok((object, record))
    }

    /// The fields a class declares, in the order UCC links them: what's
    /// declared in the class backwards (each new one goes first), then
    /// the variables in order.
    fn declarations(
        &mut self,
        source: &Source,
        object: ObjectRef,
        record: &Slot<Class>,
    ) -> Result<()> {
        let program = &source.program;
        let class_path = self.editor_path(object);
        let class_name = class_path.rsplit('.').next().unwrap_or("").to_string();
        // The class's fields, first first: a new field goes to the front,
        // a variable after the last one there is.
        let mut fields: Vec<Added> = Vec::new();
        // The flags and types of the class's variables, for its own flags.
        let mut held: Vec<(u32, Option<VarType>)> = Vec::new();
        for statement in &program.statements {
            match &statement.data {
                ProgramStatement::ConstDeclaration(c) => {
                    let header = const_header(&source.text, &c.data)?;
                    let class_ref = self.core("Const")?;
                    let (added, _) = self.add_field(
                        class_ref,
                        object,
                        &header.name,
                        OBJECT_FLAGS & !RF_PUBLIC,
                        Const {
                            field: PkgField::default(),
                            value: fstring(&header.value),
                        },
                    )?;
                    fields.insert(0, added);
                }
                ProgramStatement::EnumDeclaration(e) => {
                    let added = self.declare_enum(object, &e.data)?;
                    fields.insert(0, added);
                }
                ProgramStatement::StructDeclaration(s) => {
                    let added = self.declare_struct(program, object, &s.data)?;
                    fields.insert(0, added);
                }
                ProgramStatement::VarDeclaration(v) => {
                    // A type a variable declares is made first, and is the
                    // class's like any other.
                    let mut ty = &v.data.type_;
                    if let Type::Array(inner) = ty {
                        ty = inner;
                    }
                    match ty {
                        Type::Enum(e) => {
                            let added = self.declare_enum(object, &e.data)?;
                            fields.insert(0, added);
                        }
                        Type::Struct(st) => {
                            let added = self.declare_struct(program, object, &st.data)?;
                            fields.insert(0, added);
                        }
                        _ => {}
                    }
                    let env = self.env()?;
                    let class = env.class(&class_path)?;
                    let headers = variable_headers(
                        &class_name,
                        &v.data,
                        |n| const_value(program, &env, &class, n),
                        |n| is_auto(&env, &class, n),
                    )?;
                    let types = crate::declare::variable_types(&env, &class, &v.data);
                    for ((h, name), t) in headers.iter().zip(&v.data.names).zip(types) {
                        let (added, flags) = self.property(
                            &env,
                            &class,
                            object,
                            h,
                            &v.data.type_,
                            name.data.size.is_some(),
                        )?;
                        held.push((flags, t.ok()));
                        let at = fields
                            .iter()
                            .rposition(|a| a.property)
                            .map_or(0, |i| i + 1);
                        fields.insert(at, added);
                    }
                }
                _ => {}
            }
        }
        chain(&fields);
        let children = fields.first().map_or(ObjectRef::Null, |a| a.object);
        record.with(|c| c.state.structure.children = children);
        self.finish_class(source, object, record, &held)
    }

    fn declare_enum(
        &mut self,
        object: ObjectRef,
        e: &usagi_core::ast::EnumDeclaration,
    ) -> Result<Added> {
        let tags = enum_tags(e)?;
        let names: Vec<NameRef> = tags.iter().map(|t| self.name_ref(t)).collect();
        let class_ref = self.core("Enum")?;
        let (added, _) = self.add_field(
            class_ref,
            object,
            &e.name.string,
            OBJECT_FLAGS,
            Enum {
                field: PkgField::default(),
                names,
            },
        )?;
        Ok(added)
    }

    fn declare_struct(
        &mut self,
        program: &Program,
        object: ObjectRef,
        s: &usagi_core::ast::StructDeclaration,
    ) -> Result<Added> {
        let class_path = self.editor_path(object);

        let env = self.env()?;
        let class = env.class(&class_path)?;
        let parent = struct_parent(&env, &class, s)?;
        let parent_flags = match &parent {
            Some(p) => env.read::<Struct>(p)?.0.struct_flags.unwrap_or(0),
            None => 0,
        };
        let header = struct_header(
            s,
            parent_flags,
            |n| const_value(program, &env, &class, n),
            |n| is_auto(&env, &class, n),
        )?;
        let class_ref = self.core("Struct")?;
        let friendly = self.name_ref(&header.name);
        let (added, slot) = self.add_field(
            class_ref,
            object,
            &header.name,
            OBJECT_FLAGS,
            Struct {
                friendly_name: friendly,
                struct_flags: Some(header.flags),
                ..Struct::default()
            },
        )?;
        if let Some(parent) = &parent {
            let parent_ref = self.object(&env.path(parent))?;
            self.editor
                .set_super_struct(added.object, parent_ref)
                .map_err(|e| crate::CompileError(e.to_string()))?;
            slot.with(|s| s.field.super_field = parent_ref);
        }
        let mut members = Vec::new();
        let mut declared = s.members.iter().flat_map(|m| {
            m.data
                .names
                .iter()
                .map(move |n| (&m.data.type_, n.data.size.is_some()))
        });
        for header in &header.members {
            let Some((ty, sized)) = declared.next() else {
                bail!("A member has no declaration");
            };
            // The struct is in the package the properties are
            // looked up from.
            let env = self.env()?;
            let class = env.class(&class_path)?;
            members.push(
                self.property(&env, &class, added.object, header, ty, sized)?
                    .0,
            );
        }
        chain(&members);
        if let Some(first) = members.first() {
            slot.with(|s| s.children = first.object);
        }
        Ok(added)
    }

    /// The class's own record: its flags, config, GUID and the rest.
    fn finish_class(
        &mut self,
        source: &Source,
        object: ObjectRef,
        record: &Slot<Class>,
        held: &[(u32, Option<VarType>)],
    ) -> Result<()> {
        let program = &source.program;
        let env = self.env()?;
        let class_path = self.editor_path(object);
        let class = env.class(&class_path)?;
        let declaration = program
            .statements
            .iter()
            .find_map(|s| match &s.data {
                ProgramStatement::ClassDeclaration(c) => Some(&c.data),
                _ => None,
            })
            .expect("a class");
        let parent = env.superclass(&class);
        let parent_class = parent.as_ref().map(|p| {
            let (pr, _) = p.package.class(p.export).expect("the parent's record");
            let pk = &p.package;
            ParentClass {
                flags: pr.flags,
                config_name: pr
                    .config_name
                    .map(|n| pk.name(n.0 as usize).to_string())
                    .unwrap_or_default(),
                hide_categories: pr
                    .hide_categories
                    .as_ref()
                    .map(|h| {
                        h.iter()
                            .map(|n| pk.name(n.0 as usize).to_string())
                            .collect()
                    })
                    .unwrap_or_default(),
                native: pk.exports()[p.export].flags.0 & RF_NATIVE != 0,
            }
        });
        let uses = |flag: u32| {
            held.iter().any(|(f, t)| {
                f & flag != 0
                    || (flag != 0x4000
                        && t.as_ref()
                            .is_some_and(|t| type_has_flag(&env, t, flag, &|_| None)))
            })
        };
        let header = class_header(
            declaration,
            parent_class.as_ref(),
            |n| const_value(program, &env, &class, n),
            uses,
        )?;
        let within = match &declaration.within {
            Some(w) => match env.find_class_by_name(&class, &w.string) {
                Ok(c) => Some(env.path(&c)),
                Err(_) => bail!("Class '{}' not found", w.string),
            },
            None => match &parent {
                Some(p) => {
                    let (pr, _) = p.package.class(p.export).expect("the parent's record");
                    pr.within.and_then(|w| p.package.full_path(w))
                }
                None => Some("Core.Object".to_string()),
            },
        };
        let within = match within {
            Some(path) => self.object(&path)?,
            None => ObjectRef::Null,
        };
        let config = self.name_ref(&header.config_name);
        let hide: Vec<NameRef> = header
            .hide_categories
            .iter()
            .map(|c| self.name_ref(c))
            .collect();
        let defined = program.statements.iter().filter_map(|s| match &s.data {
            ProgramStatement::FunctionDeclaration(f) => Some(&f.data),
            _ => None,
        });
        let inherited = parent.as_ref().map_or(0, |p| {
            p.package
                .class(p.export)
                .map(|(r, _)| r.state.probe_mask)
                .unwrap_or(0)
        });
        let probe = crate::declare::probe_mask(defined, inherited);
        let [a, b, c, d] = header.guid;
        record.with(|r| {
            r.flags = header.flags;
            r.guid = Guid { a, b, c, d };
            r.within = Some(within);
            r.config_name = Some(config);
            r.hide_categories = Some(hide);
            r.state.probe_mask = probe;
        });
        if header.native {
            self.editor
                .set_flags(object, ObjectFlags(CLASS_OBJECT_FLAGS | RF_NATIVE))
                .map_err(|e| crate::CompileError(e.to_string()))?;
        }
        Ok(())
    }

    /// A property: a variable of a class, or a member of a struct. Its
    /// flags, as the class sees them (with `CPF_NeedCtorLink`), come back.
    fn property(
        &mut self,
        env: &Env,
        class: &Scope,
        outer: ObjectRef,
        header: &VariableHeader,
        ty: &Type,
        sized: bool,
    ) -> Result<(Added, u32)> {
        let mut object_flags = OBJECT_FLAGS;
        if header.private {
            object_flags &= !(RF_PUBLIC | RF_PROTECTED);
            object_flags |= RF_FINAL;
        }
        if header.protected {
            object_flags |= RF_PROTECTED;
        }
        // A dynamic array has the array property and its element's.
        let dynamic = match ty {
            Type::Array(inner) if !sized => Some(inner.as_ref()),
            Type::Array(inner) => {
                return self.simple_property(env, class, outer, header, inner, object_flags);
            }
            _ => None,
        };
        let Some(inner_type) = dynamic else {
            return self.simple_property(env, class, outer, header, ty, object_flags);
        };
        let array_class = self.core("ArrayProperty")?;
        let category = self.name_ref(header.category.as_deref().unwrap_or("None"));
        let flags = header.flags
            | if header.flags & CPF_NATIVE == 0 {
                CPF_NEED_CTOR_LINK
            } else {
                0
            };
        let (mut added, slot) = self.add_field(
            array_class,
            outer,
            &header.name,
            object_flags,
            PropertyDecl {
                array_dim: header.array_dim,
                flags,
                category,
                kind: PropertyKind::Array {
                    inner: ObjectRef::Null,
                },
                ..PropertyDecl::default()
            },
        )?;
        let inner_header = VariableHeader {
            name: header.name.clone(),
            array_dim: 1,
            flags: header.flags & INNER_FLAGS,
            category: None,
            private: false,
            protected: false,
        };
        let (inner, _) = self.simple_property(
            env,
            class,
            added.object,
            &inner_header,
            inner_type,
            OBJECT_FLAGS,
        )?;
        slot.with(|p| {
            p.kind = PropertyKind::Array {
                inner: inner.object,
            }
        });
        added.property = true;
        Ok((added, flags))
    }

    fn simple_property(
        &mut self,
        env: &Env,
        class: &Scope,
        outer: ObjectRef,
        header: &VariableHeader,
        ty: &Type,
        object_flags: u32,
    ) -> Result<(Added, u32)> {
        let (class_name, kind, struct_scope) = self.kind_of(env, class, ty)?;
        let mut flags = header.flags;
        let ctor = match &kind {
            PropertyKind::Delegate { .. } => true,
            PropertyKind::Object { .. } => {
                (flags & CPF_EDIT_INLINE != 0 && flags & CPF_EXPORT_OBJECT != 0)
                    || flags & CPF_AUTOMATED != 0
            }
            PropertyKind::Str => flags & CPF_NATIVE == 0,
            PropertyKind::Struct { .. } => {
                flags & CPF_NATIVE == 0
                    && struct_scope
                        .as_ref()
                        .is_some_and(|s| struct_has_flag(env, s, CPF_NEED_CTOR_LINK))
            }
            _ => false,
        };
        if ctor {
            flags |= CPF_NEED_CTOR_LINK;
        }
        let class_ref = self.core(class_name)?;
        let category = self.name_ref(header.category.as_deref().unwrap_or("None"));
        let (mut added, _) = self.add_field(
            class_ref,
            outer,
            &header.name,
            object_flags,
            PropertyDecl {
                array_dim: header.array_dim,
                flags,
                category,
                kind,
                ..PropertyDecl::default()
            },
        )?;
        added.property = true;
        Ok((added, flags))
    }

    /// The kind of property a type is, with the objects it names.
    fn kind_of(
        &mut self,
        env: &Env,
        class: &Scope,
        ty: &Type,
    ) -> Result<(&'static str, PropertyKind, Option<Scope>)> {
        use usagi_core::ast::PodType;
        Ok(match ty {
            Type::Pod(pod) => match pod {
                PodType::Byte => (
                    "ByteProperty",
                    PropertyKind::Byte {
                        enumeration: ObjectRef::Null,
                    },
                    None,
                ),
                PodType::Int => ("IntProperty", PropertyKind::Int, None),
                PodType::Float => ("FloatProperty", PropertyKind::Float, None),
                PodType::String => ("StrProperty", PropertyKind::Str, None),
                PodType::Name => ("NameProperty", PropertyKind::Name, None),
                PodType::Bool => ("BoolProperty", PropertyKind::Bool, None),
            },
            Type::Array(_) => bail!("An array of arrays can't be declared"),
            Type::Class(meta) => {
                let found = match env.find_cls_by_name(class, &meta.data.string) {
                    Ok(found) => found,
                    Err(_) => bail!(
                        "'class': Limitor '{}' is not a class name",
                        meta.data.string
                    ),
                };
                let meta_class = self.object(&env.cls_path(&found))?;
                let class = self.core("Class")?;
                (
                    "ClassProperty",
                    PropertyKind::Class { class, meta_class },
                    None,
                )
            }
            Type::Enum(declaration) => {
                let name = &declaration.data.name.string;
                match env.find_type_field(class, name)? {
                    Some(Field::Enum(found)) => {
                        let enumeration = self.object(&env.path(&found))?;
                        ("ByteProperty", PropertyKind::Byte { enumeration }, None)
                    }
                    _ => bail!("Unrecognized type '{name}'"),
                }
            }
            Type::Struct(declaration) => {
                let name = &declaration.data.name.string;
                match env.find_type_field(class, name)? {
                    Some(Field::Struct(found)) => {
                        let structure = self.object(&env.path(&found))?;
                        (
                            "StructProperty",
                            PropertyKind::Struct { structure },
                            Some(found),
                        )
                    }
                    _ => bail!("Unrecognized type '{name}'"),
                }
            }
            Type::Identifier(name) => {
                if name.string.eq_ignore_ascii_case("class") {
                    let meta_class = self.core("Object")?;
                    let class = self.core("Class")?;
                    return Ok((
                        "ClassProperty",
                        PropertyKind::Class { class, meta_class },
                        None,
                    ));
                }
                if name.string.eq_ignore_ascii_case("pointer") {
                    return Ok(("PointerProperty", PropertyKind::Pointer, None));
                }
                let (owner, member) = match name.string.split_once('.') {
                    Some((owner, member)) => (Some(owner), member),
                    None => (None, name.string.as_str()),
                };
                let mut scope = class.clone();
                let fresh;
                let mut env = env;
                match owner {
                    Some(owner) => match env.find_class_by_name(class, owner) {
                        Ok(found) => {
                            scope = found;
                            // The class it names may not have its types yet.
                            if let Some((source, object, record)) =
                                self.todo.remove(&owner.to_lowercase())
                            {
                                self.declarations(source, object, &record)?;
                                fresh = self.env()?;
                                env = &fresh;
                                scope = env.find_class_by_name(class, owner)?;
                            }
                        }
                        Err(_) => bail!("Unrecognized type '{}'", name.string),
                    },
                    None => {
                        if let Ok(found) = env.find_cls_by_name(class, member) {
                            let class = self.object(&env.cls_path(&found))?;
                            return Ok(("ObjectProperty", PropertyKind::Object { class }, None));
                        }
                    }
                }
                match env.find_type_field(&scope, member)? {
                    Some(Field::Enum(found)) => {
                        let enumeration = self.object(&env.path(&found))?;
                        ("ByteProperty", PropertyKind::Byte { enumeration }, None)
                    }
                    Some(Field::Struct(found)) => {
                        let structure = self.object(&env.path(&found))?;
                        (
                            "StructProperty",
                            PropertyKind::Struct { structure },
                            Some(found),
                        )
                    }
                    _ => bail!("Unrecognized type '{}'", name.string),
                }
            }
        })
    }
}

/// What the element of a dynamic array takes of the variable's flags
/// (`CPF_PropagateToArrayInner`).
const INNER_FLAGS: u32 = crate::declare::CPF_EXPORT_OBJECT
    | crate::declare::CPF_EDIT_INLINE
    | crate::declare::CPF_EDIT_INLINE_USE
    | crate::declare::CPF_EDIT_INLINE_NOTIFY
    | crate::declare::CPF_LOCALIZED
    | crate::declare::CPF_EDIT_CONST
    | crate::declare::CPF_CACHE;

/// The value of an integer constant, as the class sees it.
fn const_value(program: &Program, env: &Env, class: &Scope, name: &str) -> Option<i32> {
    for statement in &program.statements {
        if let ProgramStatement::ConstDeclaration(c) = &statement.data {
            if c.data.name.string.eq_ignore_ascii_case(name) {
                if let usagi_core::ast::Literal::Numeric(n) = &c.data.value.data {
                    if let usagi_core::ast::NumericLiteral::Integer(i) = n.data {
                        return Some(i);
                    }
                }
            }
        }
    }
    match env.find_field(class, name) {
        Ok(Some(Field::Const(text))) => text.trim().parse().ok(),
        _ => None,
    }
}

/// Whether the class named `name` has auto-instanced properties.
fn is_auto(env: &Env, class: &Scope, name: &str) -> bool {
    env.find_class_by_name(class, name)
        .ok()
        .and_then(|c| c.package.class(c.export).ok())
        .is_some_and(|(c, _)| c.flags & 0x0020_0000 != 0)
}

fn parent_name(source: &Source) -> Option<String> {
    source
        .program
        .statements
        .iter()
        .find_map(|s| match &s.data {
            ProgramStatement::ClassDeclaration(c) => {
                c.parent_class.as_ref().map(|p| p.string.clone())
            }
            _ => None,
        })
}

fn class_name_of(source: &Source) -> Option<String> {
    source
        .program
        .statements
        .iter()
        .find_map(|s| match &s.data {
            ProgramStatement::ClassDeclaration(c) => Some(c.name.string.clone()),
            _ => None,
        })
}

fn sources_named(sources: &[Source], name: &str) -> bool {
    sources
        .iter()
        .any(|s| class_name_of(s).is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

/// The class of an object of a package of the game, as an import names it.
fn class_of(packages: &Packages, package: &str, export: usize) -> (String, String) {
    let Some(loaded) = packages.get(package) else {
        return ("Core".to_string(), "Class".to_string());
    };
    match loaded.full_path(loaded.exports()[export].class) {
        Some(path) => match path.split_once('.') {
            Some((p, n)) => (p.to_string(), n.to_string()),
            None => ("Core".to_string(), path),
        },
        None => ("Core".to_string(), "Class".to_string()),
    }
}

/// A string as the engine stores it: Latin-1 if every character fits, else
/// UTF-16, with the null that ends it.
fn fstring(text: &str) -> FString {
    if text.chars().all(|c| (c as u32) < 0x100) {
        let mut bytes: Vec<u8> = text.chars().map(|c| c as u8).collect();
        bytes.push(0);
        FString::Latin1(bytes)
    } else {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.push(0);
        FString::Utf16(units)
    }
}
