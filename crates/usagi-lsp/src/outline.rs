//! The document's symbols, for the editor's outline and breadcrumbs, from
//! its last tree's symbol table.
//!
//! The class holds its consts, variables, enums (holding their values),
//! structs (holding their members), functions and states (holding their
//! consts, functions and labels). Functions' arguments, locals and consts
//! are left out.
//!
//! The tree may be older than the text. A symbol whose name an edit has
//! touched since is left out, with what it holds; a declaration an edit
//! has changed inside keeps its symbol, its range stretched over the edit.

use std::ops::Range;

use lsp_types::{DocumentSymbol, SymbolKind as Kind};
use usagi_core::symbols::{ScopeId, ScopeKind, SymbolId, SymbolKind, SymbolTable};

use crate::document::Document;
use crate::members::type_name;
use crate::navigation::Tree;

/// The document's symbols, in the text as it is now.
#[allow(deprecated)] // `DocumentSymbol::deprecated` must still be given.
pub fn symbols(document: &Document, tree: &Tree) -> Vec<DocumentSymbol> {
    let outline = Outline {
        document,
        tree,
        table: &tree.result.symbols,
    };
    let members = outline.scope(ScopeId::CLASS);
    let Some(class) = outline.table.class() else {
        return members;
    };
    let Some(name) = tree.edits.forward_span(class.span.start..class.span.end) else {
        return members;
    };
    vec![DocumentSymbol {
        name: class.name.as_str().to_string(),
        detail: class
            .parent
            .as_ref()
            .map(|p| format!("extends {}", p.as_str())),
        kind: Kind::CLASS,
        tags: None,
        deprecated: None,
        range: document.full_range(),
        selection_range: document.range(name),
        children: Some(members),
    }]
}

struct Outline<'a> {
    document: &'a Document,
    tree: &'a Tree,
    table: &'a SymbolTable,
}

impl Outline<'_> {
    /// The symbols of the scope `scope` that the outline shows, in order.
    fn scope(&self, scope: ScopeId) -> Vec<DocumentSymbol> {
        let ids = self.table.scope(scope).symbols().iter().copied();
        let mut symbols: Vec<_> = ids
            .filter(|&id| !matches!(self.table.symbol(id).kind, SymbolKind::EnumValue { .. }))
            .filter_map(|id| self.symbol(id))
            .collect();
        symbols.sort_by_key(|s| s.selection_range.start);
        symbols
    }

    #[allow(deprecated)]
    fn symbol(&self, id: SymbolId) -> Option<DocumentSymbol> {
        let symbol = self.table.symbol(id);
        let name = symbol.span.start..symbol.span.end.max(symbol.span.start);
        let name = self.tree.edits.forward_span(name)?;
        let range = match self.table.declaration_span(id) {
            Some(span) => self.forward_near(span.start..span.end),
            None => name.clone(),
        };
        // A declaration's span holds its name; stretched over edits it
        // still does.
        let range = range.start.min(name.start)..range.end.max(name.end);
        let (kind, detail, children) = match &symbol.kind {
            SymbolKind::Const { .. } => (Kind::CONSTANT, None, None),
            SymbolKind::Variable { type_, .. } => (Kind::FIELD, Some(type_name(type_)), None),
            SymbolKind::StructMember { type_, .. } => (Kind::FIELD, Some(type_name(type_)), None),
            SymbolKind::Enum => (Kind::ENUM, None, Some(self.enum_values(id))),
            SymbolKind::EnumValue { .. } => (Kind::ENUM_MEMBER, None, None),
            SymbolKind::Struct => (Kind::STRUCT, None, Some(self.scope_of(id))),
            SymbolKind::Function { return_type, .. } => {
                (Kind::METHOD, return_type.as_ref().map(type_name), None)
            }
            SymbolKind::State { extends } => (
                Kind::NAMESPACE,
                extends.as_ref().map(|e| format!("extends {}", e.as_str())),
                Some(self.scope_of(id)),
            ),
            SymbolKind::Label => (Kind::KEY, None, None),
            // Not in the scopes the outline shows.
            SymbolKind::Argument { .. } | SymbolKind::Local { .. } => {
                unreachable!("arguments and locals are in functions' scopes")
            }
        };
        Some(DocumentSymbol {
            name: symbol.name.as_str().to_string(),
            detail,
            kind,
            tags: None,
            deprecated: None,
            range: self.document.range(range),
            selection_range: self.document.range(name),
            children,
        })
    }

    /// The symbols of the struct's or state's own scope.
    fn scope_of(&self, owner: SymbolId) -> Vec<DocumentSymbol> {
        let scope = self.table.scopes().find(|(_, scope)| match scope.kind {
            ScopeKind::Struct(id) | ScopeKind::State(id) => id == owner,
            _ => false,
        });
        scope.map_or_else(Vec::new, |(scope, _)| self.scope(scope))
    }

    fn enum_values(&self, enum_: SymbolId) -> Vec<DocumentSymbol> {
        let values = self.table.scope(ScopeId::CLASS).symbols().iter().copied();
        values
            .filter(|&id| {
                matches!(self.table.symbol(id).kind, SymbolKind::EnumValue { enum_: e, .. } if e == enum_)
            })
            .filter_map(|id| self.symbol(id))
            .collect()
    }

    /// Where `span` is now, stretched over any edit inside it.
    fn forward_near(&self, span: Range<usize>) -> Range<usize> {
        self.tree.edits.forward_near(span)
    }
}
