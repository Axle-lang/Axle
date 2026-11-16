//! The locals that are another name for a field's storage.
//!
//! `let a = h.buf;` copies a pointer, not a value: `a` and `h.buf` reach one
//! allocation, and a release written against either spelling ends the other's
//! life too. The lattice keys a place by the spelling it was read through, so
//! without this table a `drop a` leaves `h.buf` readable and a `drop h.buf`
//! leaves `a` readable, each a read of released storage.
//!
//! Entry: a function body. Exit: for every local bound once, to a field or to
//! another such alias, the field place it names.
//!
//! A local written anywhere else names no single place and is left out, and so
//! is an alias of a field the body stores into: `let old = h.buf; h.buf =
//! fresh; drop old;` releases the storage the field *used* to hold, and marking
//! the field dead would refuse the program. A missed diagnostic is the side
//! that errs.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_lvalue, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExprKind, HirLValue, HirStmt, HirStmtKind};

use super::diagnostics::field_path_of;
use super::state::BindingKey;

/// Local id → the field place it is a second name for.
#[derive(Default)]
pub(super) struct FieldAliases {
    places: HashMap<u32, BindingKey>,
}

impl FieldAliases {
    /// Read the aliases off `body`, declaration order.
    pub(super) fn collect(body: &HirBlock) -> Self {
        let mut scan = Scan::default();
        scan.visit_block(body);
        let places = scan
            .places
            .into_iter()
            .filter(|(local, place)| {
                !scan.rewritten.contains(local) && !scan.stored_places.contains(place)
            })
            .collect();
        Self { places }
    }

    /// The field place `local` names, if it is an alias of one.
    pub(super) fn place_of(&self, local: u32) -> Option<BindingKey> {
        self.places.get(&local).copied()
    }

    /// Every alias of `place`, in no particular order.
    pub(super) fn locals_of(&self, place: BindingKey) -> impl Iterator<Item = u32> + '_ {
        self.places
            .iter()
            .filter(move |(_, p)| **p == place)
            .map(|(local, _)| *local)
    }
}

#[derive(Default)]
struct Scan {
    places: HashMap<u32, BindingKey>,
    rewritten: HashSet<u32>,
    stored_places: HashSet<BindingKey>,
}

impl HirVisit for Scan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                match &init.peel_transparent().kind {
                    HirExprKind::Field(field) => {
                        if let Some(path) =
                            field_path_of(&field.receiver, field.origin, field.index)
                        {
                            self.places.insert(decl.local.0, path.place);
                        }
                    }
                    HirExprKind::Local(source) => {
                        if let Some(place) = self.places.get(&source.0).copied() {
                            self.places.insert(decl.local.0, place);
                        }
                    }
                    _ => {}
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Local(id) => {
                self.rewritten.insert(id.0);
            }
            HirLValue::Field {
                receiver,
                origin,
                index,
                ..
            } => {
                if let Some(path) = field_path_of(receiver, *origin, *index) {
                    self.stored_places.insert(path.place);
                }
            }
            HirLValue::Param(_)
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => {}
        }
        walk_hir_lvalue(self, lvalue);
    }
}

/// Source-level tests of the field-alias table. Each program goes through the
/// real front end, so the alias is the one lowering produces.
#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::hir_checks::test_support::{accepts, refusals};

    /// Every diagnostic the source draws is `expected`, and there is at least one.
    /// A misuse may be reported at more than one span, so the count is not pinned.
    fn assert_refused_only_with(source: &str, expected: ErrorCode) {
        let codes = refusals(source);
        assert!(!codes.is_empty(), "the source must be refused");
        assert!(codes.iter().all(|code| *code == expected), "{:?}", codes);
    }

    /// Two-hop alias of a borrowed parameter's field, released at the end. The
    /// second hop is a `let` from a local, so the place must follow it.
    const ALIAS_CHAIN_RELEASED_FROM_A_BORROWED_PARAMETER: &str = r#"
class Cell {
    pub buf : i32[];

    constructor() {
        self.buf = new i32[2];
    }
}

fn destroy(h : Cell) : void {
    let a = h.buf;
    let b = a;
    drop b;
}

fn main() : i32 {
    let c = new Cell();
    destroy(c);
    return 0;
}
"#;

    /// Reading the alias of a borrowed parameter's field releases nothing, so it
    /// is the valid twin of the refusal above.
    const ALIAS_READ_FROM_A_BORROWED_PARAMETER: &str = r#"
class Cell {
    pub buf : i32[];

    constructor() {
        self.buf = new i32[2];
    }
}

fn first(h : Cell) : i32 {
    let a = h.buf;
    return a[0];
}

fn main() : i32 {
    let c = new Cell();
    return first(c);
}
"#;

    /// The alias names the field's storage, so dropping the field ends the
    /// alias too: reading it afterwards reads released storage.
    const ALIAS_READ_AFTER_ITS_FIELD_IS_DROPPED: &str = r#"
class Cell {
    pub buf : i32[];

    constructor() {
        self.buf = new i32[2];
    }
}

fn main() : i32 {
    let mut h : Cell = new Cell();
    let mut a : i32[] = h.buf;
    drop h.buf;
    return a[0];
}
"#;

    /// The second hop is a `let` from a local alias, so dropping it releases the
    /// field's storage, and the field read after it reads released storage.
    const FIELD_READ_AFTER_A_DROP_THROUGH_A_SECOND_ALIAS: &str = r#"
class Cell {
    pub buf : i32[];

    constructor() {
        self.buf = new i32[2];
    }
}

fn main() : i32 {
    let mut h : Cell = new Cell();
    let mut a : i32[] = h.buf;
    let mut b : i32[] = a;
    drop b;
    return h.buf[0];
}
"#;

    /// A sibling field is a different place: dropping `h.other` leaves the alias
    /// of `h.buf` readable.
    const ALIAS_READ_AFTER_A_SIBLING_FIELD_IS_DROPPED: &str = r#"
class Cell {
    pub buf : i32[];
    pub other : i32[];

    constructor() {
        self.buf = new i32[2];
        self.other = new i32[2];
    }
}

fn main() : i32 {
    let mut h : Cell = new Cell();
    let a : i32[] = h.buf;
    drop h.other;
    return a[0];
}
"#;

    /// The alias table ignores an alias of a field the body stores into: the
    /// store puts a fresh buffer in the field, so dropping the old one through
    /// the alias releases storage the field no longer holds.
    const ALIAS_OF_A_FIELD_THEN_REFILLED_IS_DROPPED: &str = r#"
class Cell {
    pub buf : i32[];

    constructor() {
        self.buf = new i32[2];
    }
}

fn main() : i32 {
    let mut h : Cell = new Cell();
    let mut old : i32[] = h.buf;
    h.buf = new i32[2];
    drop old;
    return h.buf[0];
}
"#;

    #[test]
    fn test_field_alias_chain_released_from_a_borrowed_parameter_is_e0514() {
        assert_refused_only_with(
            ALIAS_CHAIN_RELEASED_FROM_A_BORROWED_PARAMETER,
            ErrorCode::E0514,
        );
    }

    #[test]
    fn test_field_alias_read_from_a_borrowed_parameter_is_accepted() {
        assert!(
            accepts(ALIAS_READ_FROM_A_BORROWED_PARAMETER),
            "{:?}",
            refusals(ALIAS_READ_FROM_A_BORROWED_PARAMETER)
        );
    }

    #[test]
    fn test_field_alias_read_after_its_field_is_dropped_is_e0506() {
        assert_refused_only_with(ALIAS_READ_AFTER_ITS_FIELD_IS_DROPPED, ErrorCode::E0506);
    }

    #[test]
    fn test_field_read_after_a_drop_through_a_second_alias_is_e0506() {
        assert_refused_only_with(
            FIELD_READ_AFTER_A_DROP_THROUGH_A_SECOND_ALIAS,
            ErrorCode::E0506,
        );
    }

    #[test]
    fn test_field_alias_read_after_a_sibling_field_is_dropped_is_accepted() {
        assert!(
            accepts(ALIAS_READ_AFTER_A_SIBLING_FIELD_IS_DROPPED),
            "{:?}",
            refusals(ALIAS_READ_AFTER_A_SIBLING_FIELD_IS_DROPPED)
        );
    }

    #[test]
    fn test_field_alias_of_a_field_the_body_refills_is_dropped_is_accepted() {
        assert!(
            accepts(ALIAS_OF_A_FIELD_THEN_REFILLED_IS_DROPPED),
            "{:?}",
            refusals(ALIAS_OF_A_FIELD_THEN_REFILLED_IS_DROPPED)
        );
    }
}
