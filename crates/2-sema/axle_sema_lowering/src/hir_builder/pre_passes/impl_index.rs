//! The unit's `impl Trait for Type` blocks, gathered by the trait they name.
//!
//! A block is written at module level, anywhere in the unit, so pass 1
//! (reserving one function slot per method) and pass 3 (lowering the bodies)
//! reach a trait's blocks through this index rather than through the trait's
//! own declaration. The index also holds the names of the types the unit
//! declares: such a type names its traits in its own header, and is never the
//! target of a block.
//!
//! Entry: the unit's AST. Exit: blocks in source order per trait name; a block
//! whose trait the unit does not declare is listed under that name too, and
//! refused by pass 3 (E0800).

use std::collections::{HashMap, HashSet};

use axle_ast::declaration::DeclarationKind;
use axle_ast::declaration::TraitImpl;
use axle_ast::program::Program;

/// Every impl block of a unit, by the trait it names, and every type name the
/// unit declares.
pub(super) struct ImplIndex<'a> {
    by_trait: HashMap<&'a str, Vec<&'a TraitImpl>>,
    declared_types: HashSet<&'a str>,
}

impl<'a> ImplIndex<'a> {
    /// Gather the blocks and the declared type names of `ast`.
    pub(super) fn of_unit(ast: &'a Program) -> Self {
        let mut by_trait: HashMap<&'a str, Vec<&'a TraitImpl>> = HashMap::new();
        let mut declared_types = HashSet::new();
        for decl in &ast.declarations {
            match &decl.kind {
                DeclarationKind::Impl(block) => {
                    if let Some(name) = block.trait_name() {
                        by_trait.entry(name).or_default().push(block);
                    }
                }
                DeclarationKind::Struct(s) => {
                    declared_types.insert(s.name.as_str());
                }
                DeclarationKind::Enum(e) => {
                    declared_types.insert(e.name.as_str());
                }
                DeclarationKind::Class(c) => {
                    declared_types.insert(c.name.as_str());
                }
                DeclarationKind::Exception(e) => {
                    declared_types.insert(e.name.as_str());
                }
                DeclarationKind::Trait(t) => {
                    declared_types.insert(t.name.as_str());
                }
                DeclarationKind::Function(_)
                | DeclarationKind::Variable(_)
                | DeclarationKind::TypeAlias(_)
                | DeclarationKind::Use(_) => {}
            }
        }
        ImplIndex {
            by_trait,
            declared_types,
        }
    }

    /// The blocks naming `trait_name`, in source order.
    pub(super) fn blocks_of(&self, trait_name: &str) -> &[&'a TraitImpl] {
        self.by_trait
            .get(trait_name)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// The names of the types the unit declares.
    pub(super) fn declared_types(&self) -> &HashSet<&'a str> {
        &self.declared_types
    }
}
