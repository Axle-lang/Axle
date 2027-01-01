//! Which records of a program come from one declaration, and which types name
//! another in their header.
//!
//! An editor asks both for every declaration on screen, and each answer read off
//! the program is a walk over all of its functions or types. They are filed once
//! instead, and [`Analysis`](crate::session::analysis::Analysis) keeps the index for
//! as long as the program.
//!
//! Entry: a program. Exit: the records of a declaration, and the declarers of a
//! type, in the order of the program's tables.

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};

use axle_hir::program::{HirFunction, HirProgram};

use super::type_nav;

/// The declarations of one program.
#[derive(Debug, Clone, Default)]
pub(crate) struct DeclarationIndex {
    records: HashMap<DeclarationKey, Vec<FunctionId>>,
    declarers: HashMap<TypeId, Vec<TypeId>>,
}

/// What the records of one `fn` of the text share. A method carries the span of its
/// class, so its body tells it from its siblings, and its name tells two that have
/// none.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DeclarationKey {
    span: Span,
    body: Span,
    name: String,
}

impl DeclarationKey {
    fn of(function: &HirFunction) -> Self {
        Self {
            span: function.span,
            body: function.body.span,
            name: function.member_name().to_string(),
        }
    }
}

impl DeclarationIndex {
    pub(crate) fn of(hir: &HirProgram) -> Self {
        let mut index = Self::default();
        for function in &hir.functions {
            let key = DeclarationKey::of(function);
            index.records.entry(key).or_default().push(function.id);
        }
        // An instance is a record made from its template, which already answers.
        let written = hir
            .types
            .iter()
            .filter(|(_, def)| def.instantiated_from().is_none());
        for (declarer, def) in written {
            for named in type_nav::named_in_header(def) {
                index.declarers.entry(named).or_default().push(*declarer);
            }
        }
        index
    }

    /// Every record of the declaration `function` comes from, itself included: one
    /// for each instance of a generic.
    pub(crate) fn records_of(&self, function: &HirFunction) -> &[FunctionId] {
        let records = self.records.get(&DeclarationKey::of(function));
        records.map_or(&[], Vec::as_slice)
    }

    /// Every type that names `target` in its header.
    pub(crate) fn declarers_of(&self, target: TypeId) -> &[TypeId] {
        self.declarers.get(&target).map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::analysis::analyze_once;

    const SOURCE: &str = "\
trait Area { fn area(self) : i32; }
struct Tile : Area { side : i32; fn area(self) : i32 { return self.side; } }
class Shape : Area { n : i32; Shape() { self.n = 0; } fn area(self) : i32 { return self.n; } }
fn same<T>(x : T) : T { return x; }
fn main() : i32 { return same<i32>(1) + same<i64>(2) as i32; }
";

    /// The index answers what a walk over the program does, for every declaration.
    #[test]
    fn test_declaration_index_agrees_with_a_walk_of_the_program() {
        let report = analyze_once(SOURCE, "declarations.axle");
        let hir = &report.analysis.as_ref().expect("an analysis").hir;
        let index = DeclarationIndex::of(hir);

        let mut declared = 0;
        for (id, _) in &hir.types {
            let walked = type_nav::declarers(hir, *id);
            declared += walked.len();
            assert_eq!(index.declarers_of(*id), walked);
        }
        assert!(declared > 0, "a type of the fixture names another");

        for function in &hir.functions {
            let key = DeclarationKey::of(function);
            let same = hir
                .functions
                .iter()
                .filter(|f| DeclarationKey::of(f) == key);
            let walked: Vec<FunctionId> = same.map(|f| f.id).collect();
            assert_eq!(index.records_of(function), walked);
        }
    }
}
