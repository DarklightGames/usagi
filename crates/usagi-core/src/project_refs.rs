//! The uses of a declaration, or of a class, across a project: what a rename
//! has to change. See `docs/RENAME.md`.
//!
//! Every name a file's [`SymbolTable`] records is looked up as the compiler
//! would find it, in each class of the project, and kept if it's the
//! subject. A name that matches the subject's but can't be told apart from a
//! use of it (an enum value written where its type isn't known, a member of
//! something whose type isn't) is [`Uses::uncertain`], so that a rename can
//! refuse rather than miss one or change another's.
//!
//! A name is resolved by what it's written as (see [`resolve_written`]):
//! `Name`, `Class.Name`, `Package.Class` and `Package.Class.Name`.

use std::collections::HashSet;
use std::ops::Range;

use crate::ast::{AstSpan, FunctionModifierType, FunctionTypeType, Identifier, VarModifier};
use crate::project::{ClassId, Declaration, Lookup, Project};
use crate::project_lint::{Used, family, in_within, inherited_lookup, member_used};
use crate::symbols::{
    DefaultMember, MemberOf, NameRole, Namespace, ReferenceKind, ScopeKind, SymbolKind,
    SymbolTable, WrittenName,
};
use crate::typing::{self, Typed};

/// What's renamed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Subject {
    /// A declaration: a variable, function, state, const, struct, enum and
    /// the like, or a local or argument. A function stands for its whole
    /// family, the functions that override each other (see [`family`]).
    Declaration(Declaration),
    /// A class.
    Class(ClassId),
}

/// How a name uses the subject.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UseKind {
    /// Its own declaration.
    Declaration,
    /// A name in the file that declares it.
    Reference,
    /// A name another class uses, found in the classes it extends (or the
    /// one it's `within`).
    Inherited,
    /// A member of another object, class or struct (`Other.Name`).
    Member,
    /// A name in `defaultproperties`.
    Default,
    /// A name written in a declaration or a literal: a type, `extends`, a
    /// class literal and the like.
    Written,
}

/// A use of the subject: the span of its name, in the file of `class`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    pub class: ClassId,
    pub span: Range<usize>,
    pub kind: UseKind,
}

/// The uses of a subject, in order of class, then position.
#[derive(Debug, Default)]
pub struct Uses {
    /// The names that are the subject's.
    pub found: Vec<Use>,
    /// Names written as the subject's is that can't be told from uses of it,
    /// or from another's.
    pub uncertain: Vec<Use>,
}

/// What a name, or a part of one, means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolved {
    Class(ClassId),
    Declaration(Declaration),
}

/// What the parts of `written`, a type's name as written in `from` (`Name`,
/// `Class.Name`, `Package.Class` or `Package.Class.Name`), are: a part that's
/// a package, or that the project doesn't have, is `None`.
///
/// A bare name is a class if there's one, as UCC looks classes up first, and
/// otherwise a struct or enum of the class or its parents
/// (`GetVarType`, `Editor/Src/UnScrCom.cpp`). Of two parts, a class and a
/// type it declares come first; then a package and a class.
pub fn resolve_written(project: &Project, from: ClassId, written: &str) -> Vec<Option<Resolved>> {
    let parts: Vec<&str> = written.split('.').collect();
    let type_of = |owner: ClassId, name: &str| {
        project
            .lookup(owner, Namespace::Type, name)
            .found()
            .map(Resolved::Declaration)
    };
    match parts.as_slice() {
        [name] => vec![
            project
                .class_from(from, name)
                .map(Resolved::Class)
                .or_else(|| {
                    project
                        .resolve_type(from, name)
                        .found()
                        .map(Resolved::Declaration)
                }),
        ],
        [first, second] => {
            if let Some(owner) = project.class_from(from, first) {
                if let Some(member) = type_of(owner, second) {
                    return vec![Some(Resolved::Class(owner)), Some(member)];
                }
            }
            match project.class_from(from, written) {
                Some(class) => vec![None, Some(Resolved::Class(class))],
                None => vec![project.class_from(from, first).map(Resolved::Class), None],
            }
        }
        [package, class, name] => {
            let owner = project.class_from(from, &format!("{package}.{class}"));
            vec![
                None,
                owner.map(Resolved::Class),
                owner.and_then(|owner| type_of(owner, name)),
            ]
        }
        _ => vec![None; parts.len()],
    }
}

/// What the written name `written`, in `from`, means for each of its parts.
fn resolve_name(project: &Project, from: ClassId, written: &WrittenName) -> Vec<Option<Resolved>> {
    let name = written.name.as_str();
    let class = |name: &str| {
        let class = project.class_from(from, name);
        // A package, then the class, or the class alone.
        let mut parts = vec![None; name.split('.').count()];
        *parts.last_mut().expect("a name has a part") = class.map(Resolved::Class);
        parts
    };
    match written.role {
        NameRole::Type => resolve_written(project, from, name),
        NameRole::ClassLimit
        | NameRole::Parent
        | NameRole::Within
        | NameRole::DependsOn
        | NameRole::ObjectClass
        | NameRole::ClassPath => class(name),
        NameRole::StructParent => vec![
            project
                .resolve_type(from, name)
                .found()
                .map(Resolved::Declaration),
        ],
        NameRole::StateParent => vec![
            project
                .lookup(from, Namespace::State, name)
                .found()
                .map(Resolved::Declaration),
        ],
        NameRole::Ignores => vec![
            project
                .lookup(from, Namespace::Function, name)
                .found()
                .map(Resolved::Declaration),
        ],
    }
}

/// The function declarations of `head`'s family: the functions whose family
/// has that head, `head` among them.
fn family_members(project: &Project, head: Declaration) -> HashSet<Declaration> {
    let name = project.symbol(head).name.as_str().to_string();
    let mut members = HashSet::from([head]);
    for class in project.classes() {
        for (id, symbol) in project.table(class).iter() {
            let named = symbol.name.as_str().eq_ignore_ascii_case(&name);
            if named && matches!(symbol.kind, SymbolKind::Function { .. }) {
                let declaration = Declaration { class, symbol: id };
                if family(project, declaration) == head {
                    members.insert(declaration);
                }
            }
        }
    }
    members
}

/// The span of a use, as a range.
fn range(span: &AstSpan) -> Range<usize> {
    span.start..span.end
}

/// What's looked for, with what's worked out once about it.
struct Search<'p> {
    project: &'p Project,
    subject: Subject,
    /// The declarations that count: a function's family, or the one.
    targets: HashSet<Declaration>,
    /// The subject's name, in any case.
    name: String,
    found: Vec<Use>,
    uncertain: Vec<Use>,
    /// An offset to find the meaning of, in the class searched (see
    /// [`subject_at`]), and what it was.
    at: Option<usize>,
    located: Option<(Resolved, Range<usize>)>,
    /// Whether the subject is the only enum value of its name in the
    /// project: a name nothing else declares that's written as it is can only
    /// be it, whichever enum the code expects.
    only_value: bool,
}

impl Search<'_> {
    fn matches(&self, resolved: Option<Resolved>) -> bool {
        match (resolved, self.subject) {
            (Some(Resolved::Class(class)), Subject::Class(subject)) => class == subject,
            (Some(Resolved::Declaration(declaration)), _) => self.targets.contains(&declaration),
            _ => false,
        }
    }

    fn named(&self, name: &str) -> bool {
        name.eq_ignore_ascii_case(&self.name)
    }

    fn add(&mut self, class: ClassId, span: &AstSpan, kind: UseKind) {
        self.found.push(Use {
            class,
            span: range(span),
            kind,
        });
    }

    fn doubt(&mut self, class: ClassId, span: &AstSpan, kind: UseKind) {
        self.uncertain.push(Use {
            class,
            span: range(span),
            kind,
        });
    }

    /// Records a name that resolved to `resolved`, if it's the subject's, or
    /// as uncertain if it didn't resolve and is named as the subject is.
    fn record(
        &mut self,
        class: ClassId,
        name: &str,
        span: &AstSpan,
        resolved: Option<Resolved>,
        kind: UseKind,
    ) {
        if let (Some(at), Some(resolved)) = (self.at, resolved) {
            if span.start <= at && at < span.end && self.located.is_none() {
                self.located = Some((resolved, range(span)));
            }
        }
        if self.matches(resolved) {
            self.add(class, span, kind);
        } else if resolved.is_none() && self.named(name) {
            self.doubt(class, span, kind);
        }
    }

    fn class(&mut self, class: ClassId) {
        let project = self.project;
        let table = project.table(class);
        self.declarations(class, table);
        self.unresolved(class, table);
        self.members(class, table);
        self.defaults(class, table);
        for written in table.written_names() {
            self.written(class, written);
        }
    }

    /// The declaration and the references in its own file.
    fn declarations(&mut self, class: ClassId, table: &SymbolTable) {
        match self.subject {
            Subject::Class(subject) if subject == class => {
                let info = table.class().expect("an indexed class has one");
                self.add(class, &info.span, UseKind::Declaration);
            }
            _ => {}
        }
        let mut targets: Vec<Declaration> = (self.targets.iter())
            .filter(|d| d.class == class)
            .copied()
            .collect();
        targets.sort_by_key(|d| d.symbol.index());
        for declaration in targets {
            let symbol = table.symbol(declaration.symbol);
            self.add(class, &symbol.span, UseKind::Declaration);
            for reference in table.references_to(declaration.symbol) {
                self.add(class, &reference.span, UseKind::Reference);
            }
        }
    }

    /// Names the file doesn't declare, which its parents may, or which
    /// may be a class or a type, or an enum's value.
    fn unresolved(&mut self, class: ClassId, table: &SymbolTable) {
        let project = self.project;
        for used in table.unresolved_uses() {
            let name = used.name.as_str();
            let lookup = inherited_lookup(project, class, used.scope, &used.namespaces, name);
            let found = match lookup {
                Lookup::Found(declaration) => Some(Resolved::Declaration(declaration)),
                _ => match in_within(project, class, &used.namespaces, name) {
                    Lookup::Found(declaration) => Some(Resolved::Declaration(declaration)),
                    _ => project
                        .class_from(class, name)
                        .map(Resolved::Class)
                        .or_else(|| {
                            project
                                .resolve_type(class, name)
                                .found()
                                .map(Resolved::Declaration)
                        }),
                },
            };
            // An enum's value, found by the type expected: the project
            // can't say which enum's.
            let value = found.is_none() && project.is_global_name(name);
            if value && self.named(name) && self.only_value {
                self.add(class, &used.span, UseKind::Inherited);
            } else if value && self.named(name) {
                self.doubt(class, &used.span, UseKind::Inherited);
            } else {
                self.record(class, name, &used.span, found, UseKind::Inherited);
            }
        }
    }

    /// Members of other objects, classes and structs.
    fn members(&mut self, class: ClassId, table: &SymbolTable) {
        let project = self.project;
        for member in table.member_uses() {
            // Of an object or a struct: its type's member.
            if let MemberOf::Object(base) = &member.of {
                let typed = typing::type_of(project, class, member.scope, base);
                let namespaces = match member.kind {
                    ReferenceKind::Call => [Namespace::Function, Namespace::Value],
                    _ => [Namespace::Value, Namespace::Function],
                };
                let found = typed.and_then(|typed| {
                    (namespaces.iter()).find_map(|&ns| {
                        typing::member_declaration(project, &typed, ns, &member.name)
                    })
                });
                if let Some(declaration) = found {
                    let resolved = Some(Resolved::Declaration(declaration));
                    self.record(class, &member.name, &member.span, resolved, UseKind::Member);
                    continue;
                }
            }
            let resolved = match member_used(project, class, member) {
                Used::Declared(declaration) => Some(Resolved::Declaration(declaration)),
                _ => None,
            };
            self.record(class, &member.name, &member.span, resolved, UseKind::Member);
        }
    }

    /// Names in `defaultproperties`.
    fn defaults(&mut self, class: ClassId, table: &SymbolTable) {
        let project = self.project;
        for property in table.unresolved_default_properties() {
            let found = project
                .lookup(class, Namespace::Value, &property.name)
                .found()
                .map(Resolved::Declaration);
            self.record(
                class,
                &property.name,
                &property.span,
                found,
                UseKind::Default,
            );
        }
        for function in table.unresolved_default_functions() {
            let (owner, name) = match function.name.as_str().rsplit_once('.') {
                None => (Some(class), function.name.as_str()),
                Some((qualifier, name)) => (project.class_from(class, qualifier), name),
            };
            let found = owner.and_then(|owner| {
                let found = project.lookup(owner, Namespace::Function, name);
                found.found().map(Resolved::Declaration)
            });
            // Any identifier given as a value may be a function; an enum's
            // value, or a name, the property's type says which. A value that
            // isn't a function of the subject's name, only maybe an enum's.
            if found.is_some() {
                let span = last_part(function.name.as_str(), &function.span);
                self.record(class, name, &span, found, UseKind::Default);
            } else if self.named(name) && !matches!(self.subject, Subject::Class(_)) {
                let span = last_part(function.name.as_str(), &function.span);
                if self.only_value {
                    self.add(class, &span, UseKind::Default);
                } else {
                    self.doubt(class, &span, UseKind::Default);
                }
            }
        }
        for member in table.default_members() {
            let found = default_member(project, class, member);
            self.record(class, &member.name, &member.span, found, UseKind::Default);
        }
    }

    /// A name written in a declaration or a literal.
    fn written(&mut self, class: ClassId, written: &WrittenName) {
        let resolved = resolve_name(self.project, class, written);
        for ((part, span), resolved) in written.parts().into_iter().zip(resolved) {
            self.record(class, part, &span, resolved, UseKind::Written);
        }
    }
}

/// The span of the part of `name` after its last dot, in `span`.
fn last_part(name: &str, span: &AstSpan) -> AstSpan {
    let start = match name.rfind('.') {
        Some(dot) => span.start + dot + 1,
        None => span.start,
    };
    AstSpan {
        start,
        end: span.end,
        line: span.line,
    }
}

/// What a name `defaultproperties` assigns inside another value is: a
/// property of a `Begin Object` block's class, or a member of the struct the
/// value is, found through the types of the values it's in.
fn default_member(project: &Project, from: ClassId, member: &DefaultMember) -> Option<Resolved> {
    let class = match &member.class {
        Some(name) => project.class_from(from, name)?,
        None => from,
    };
    let scope = crate::symbols::ScopeId::CLASS;
    if member.path.is_empty() {
        let found = project.lookup(class, Namespace::Value, &member.name);
        return found.found().map(Resolved::Declaration);
    }
    let operand = member.operand(member.path.len())?;
    let typed: Typed = typing::type_of(project, class, scope, &operand)?;
    let declaration = typing::member_declaration(project, &typed, Namespace::Value, &member.name)?;
    Some(Resolved::Declaration(declaration))
}

/// Every use of `subject` in `project`.
pub fn uses(project: &Project, subject: Subject) -> Uses {
    let (targets, name) = match subject {
        Subject::Declaration(declaration) => {
            let symbol = project.symbol(declaration);
            let targets = match symbol.kind {
                SymbolKind::Function { .. } if is_class_member(project, declaration) => {
                    family_members(project, family(project, declaration))
                }
                _ => HashSet::from([declaration]),
            };
            (targets, symbol.name.as_str().to_string())
        }
        Subject::Class(class) => (HashSet::new(), project.name(class).to_string()),
    };
    let only_value = matches!(
        subject,
        Subject::Declaration(d) if matches!(project.symbol(d).kind, SymbolKind::EnumValue { .. })
    ) && project
        .classes()
        .flat_map(|class| project.table(class).iter())
        .filter(|(_, s)| {
            matches!(s.kind, SymbolKind::EnumValue { .. })
                && s.name.as_str().eq_ignore_ascii_case(&name)
        })
        .count()
        == 1;
    let mut search = Search {
        project,
        subject,
        targets,
        name,
        found: Vec::new(),
        uncertain: Vec::new(),
        at: None,
        located: None,
        only_value,
    };
    for class in project.classes() {
        search.class(class);
    }
    let order = |u: &Use| (u.class, u.span.start, u.span.end);
    let mut found = search.found;
    found.sort_by_key(order);
    found.dedup_by_key(|u| order(u));
    let mut uncertain = search.uncertain;
    uncertain.sort_by_key(order);
    uncertain.dedup_by_key(|u| order(u));
    Uses { found, uncertain }
}

/// Whether `declaration` is declared in a class's or a state's scope, where
/// another class's function can override it.
fn is_class_member(project: &Project, declaration: Declaration) -> bool {
    let table = project.table(declaration.class);
    let scope = table.scope(project.symbol(declaration).scope);
    matches!(scope.kind, ScopeKind::Class | ScopeKind::State(_))
}

/// The name of the subject of a rename, as it's declared.
pub fn subject_name(project: &Project, subject: Subject) -> Identifier {
    match subject {
        Subject::Declaration(declaration) => project.symbol(declaration).name.clone(),
        Subject::Class(class) => Identifier::new(project.name(class)),
    }
}

/// What the name at `offset` in `class`'s file is, and the name's span: its
/// own declaration, or any use of it that [`uses`] would find, in code, in
/// `defaultproperties` or written in a declaration. `None` if the offset
/// isn't in a name, or the name isn't one the project can resolve. The
/// cursor may be just after the name.
pub fn subject_at(
    project: &Project,
    class: ClassId,
    offset: usize,
) -> Option<(Subject, Range<usize>)> {
    subject_exactly_at(project, class, offset)
        .or_else(|| subject_exactly_at(project, class, offset.checked_sub(1)?))
}

fn subject_exactly_at(
    project: &Project,
    class: ClassId,
    at: usize,
) -> Option<(Subject, Range<usize>)> {
    let table = project.table(class);
    let hit = |span: &AstSpan| span.start <= at && at < span.end;
    if let Some(info) = table.class() {
        if hit(&info.span) {
            return Some((Subject::Class(class), range(&info.span)));
        }
    }
    let declaration = |symbol| Subject::Declaration(Declaration { class, symbol });
    if let Some((id, symbol)) = table.iter().find(|(_, s)| hit(&s.span)) {
        return Some((declaration(id), range(&symbol.span)));
    }
    if let Some(reference) = table.references().iter().find(|r| hit(&r.span)) {
        return Some((declaration(reference.symbol), range(&reference.span)));
    }
    let mut search = Search {
        project,
        subject: Subject::Class(class),
        targets: HashSet::new(),
        name: String::new(),
        found: Vec::new(),
        uncertain: Vec::new(),
        at: Some(at),
        located: None,
        only_value: false,
    };
    search.class(class);
    let (resolved, span) = search.located?;
    let subject = match resolved {
        Resolved::Class(class) => Subject::Class(class),
        Resolved::Declaration(declaration) => Subject::Declaration(declaration),
    };
    Some((subject, span))
}

/// Why `subject` can't be renamed to `new_name`, a valid name, given its
/// `uses`: the classes the engine's C++ names, and the names the new one
/// would be taken for. See `docs/RENAME.md`.
pub fn check_rename(
    project: &Project,
    subject: Subject,
    new_name: &str,
    uses: &Uses,
) -> Result<(), String> {
    let declaration = match subject {
        Subject::Declaration(declaration) => declaration,
        Subject::Class(class) => return check_class_rename(project, class, new_name),
    };
    let symbol = project.symbol(declaration);
    let name = symbol.name.as_str();
    let (namespaces, targets): (&[Namespace], HashSet<Declaration>) = match &symbol.kind {
        SymbolKind::Function { .. } if is_class_member(project, declaration) => (
            &[Namespace::Function, Namespace::Value],
            family_members(project, family(project, declaration)),
        ),
        SymbolKind::Variable { .. } | SymbolKind::Const { .. } => (
            &[Namespace::Value, Namespace::Function],
            HashSet::from([declaration]),
        ),
        SymbolKind::State { .. } => (&[Namespace::State], HashSet::from([declaration])),
        SymbolKind::Struct | SymbolKind::Enum => (&[Namespace::Type], HashSet::from([declaration])),
        SymbolKind::EnumValue { .. } | SymbolKind::StructMember { .. } => {
            (&[Namespace::Value], HashSet::from([declaration]))
        }
        other => {
            let kind = match other {
                SymbolKind::Label => "label",
                SymbolKind::Function { .. } => "function",
                _ => "local or argument",
            };
            return Err(format!("renaming a {kind} isn't supported here"));
        }
    };
    for target in &targets {
        let symbol = project.symbol(*target);
        let native = match &symbol.kind {
            SymbolKind::Function {
                modifiers, types, ..
            } => {
                modifiers.contains(&FunctionModifierType::Native)
                    || modifiers.contains(&FunctionModifierType::Intrinsic)
                    || types.iter().any(|t| {
                        matches!(
                            t,
                            FunctionTypeType::Operator
                                | FunctionTypeType::PreOperator
                                | FunctionTypeType::PostOperator
                        )
                    })
            }
            SymbolKind::Variable { modifiers, .. } => modifiers.contains(&VarModifier::Native),
            _ => false,
        };
        if native {
            return Err(format!(
                "`{name}` is declared native or as an operator in {}: native code names it",
                project.name(target.class)
            ));
        }
    }
    if name.eq_ignore_ascii_case(new_name) {
        return Ok(());
    }
    let new = Identifier::new(new_name);
    for target in &targets {
        let table = project.table(target.class);
        let scope = table.scope(project.symbol(*target).scope);
        let taken = namespaces
            .iter()
            .any(|&ns| !scope.declarations(ns, &new).is_empty());
        if taken {
            return Err(format!(
                "`{new_name}` is already declared in {}",
                project.name(target.class)
            ));
        }
        // A member of a class collides with a name of the classes it
        // extends, and of those that extend it.
        if matches!(scope.kind, ScopeKind::Class) {
            for class in project.classes() {
                if !project.is_subclass(class, target.class) {
                    continue;
                }
                for &ns in namespaces {
                    if let Lookup::Found(found) = project.lookup(class, ns, new_name) {
                        return Err(format!(
                            "`{new_name}` is already declared in {}",
                            project.name(found.class)
                        ));
                    }
                }
            }
        }
    }
    // Where the name is used as itself, the new one mustn't mean something
    // else: a local or argument of that name, or a member the class has.
    for used in &uses.found {
        if !matches!(used.kind, UseKind::Reference | UseKind::Inherited) {
            continue;
        }
        let table = project.table(used.class);
        let at = used.span.start;
        let mut scope = (table.references().iter())
            .find(|r| r.span.start == at)
            .map(|r| r.scope)
            .or_else(|| {
                (table.unresolved_uses().iter())
                    .find(|u| u.span.start == at)
                    .map(|u| u.scope)
            });
        while let Some(id) = scope {
            let declared = table.scope(id);
            if namespaces
                .iter()
                .any(|&ns| !declared.declarations(ns, &new).is_empty())
            {
                return Err(format!(
                    "`{new_name}` is declared where `{name}` is used, in {}",
                    project.name(used.class)
                ));
            }
            scope = declared.parent;
        }
    }
    if matches!(symbol.kind, SymbolKind::EnumValue { .. }) && project.is_global_name(new_name) {
        return Err(format!("`{new_name}` is already the name of an enum value"));
    }
    Ok(())
}

/// Why a class can't be renamed to `new_name`: C++ names it, the project has
/// a class of that name, or a struct or enum that the name would be taken
/// for (UCC looks classes up first).
fn check_class_rename(project: &Project, class: ClassId, new_name: &str) -> Result<(), String> {
    let name = project.name(class);
    if project.table(class).class().is_some_and(|c| c.is_native) {
        return Err(format!("`{name}` is a native class: native code names it"));
    }
    if name.eq_ignore_ascii_case(new_name) {
        return Ok(());
    }
    if project.class(new_name).is_some() {
        return Err(format!("there's already a class `{new_name}`"));
    }
    for other in project.classes() {
        let table = project.table(other);
        let declared = table.iter().any(|(_, s)| {
            matches!(s.kind, SymbolKind::Struct | SymbolKind::Enum)
                && s.name.as_str().eq_ignore_ascii_case(new_name)
        });
        if declared {
            return Err(format!(
                "`{new_name}` is a struct or enum of {}, and would be taken for it",
                project.name(other)
            ));
        }
    }
    Ok(())
}
