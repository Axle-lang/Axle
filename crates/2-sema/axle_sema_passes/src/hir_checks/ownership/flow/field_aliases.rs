//! The locals that are another name for a field's storage.
//!
//! `let a = h.buf;` copies a pointer, not a value: `a` and `h.buf` reach one
//! allocation, and a release written against either spelling ends the other's
//! life too. The lattice keys a place by the spelling it was read through, so
//! without this table a `drop a` leaves `h.buf` readable and a `drop h.buf`
//! leaves `a` readable, each a read of released storage. A transfer is the same
//! question: handing `a` to a new owner hands `h.buf` on, which `h` still
//! releases at teardown (E0502, charged by `transfers`).
//!
//! Entry: a function body. Exit: for every local whose every write binds it to
//! one field place — a `let` from the field, or from another such alias — that
//! place.
//!
//! The binding is kept by `ownership::place_aliases`, the tracker the escape
//! checks walk with, and read through its *sole-place* reading: a local written
//! anything else, on any path, names no single place and is left out. So is a
//! `let` from an alias some earlier write, or a later turn of the loop, already
//! made ambiguous. And so is an alias of a field the body stores into after the
//! alias was bound: `let old = h.buf; h.buf = fresh; drop old;` releases the
//! storage the field *used* to hold, and marking the field dead would refuse
//! the program. A store the alias follows is no such case: the alias names what
//! the store left there, as it does once a constructor's body is spliced into
//! its caller. A missed diagnostic is the side that errs.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirLValue, PlaceRef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_lvalue, HirVisit};

use super::diagnostics::field_path_of;
use super::state::BindingKey;
use crate::error::SemanticError;
use crate::hir_checks::ownership::place_aliases::{AliasWalk, PlaceAliases};

/// Local id → the field place it is a second name for.
#[derive(Default)]
pub(super) struct FieldAliases {
    places: HashMap<LocalId, BindingKey>,
}

impl FieldAliases {
    /// Read the aliases off `body`.
    pub(super) fn collect(body: &HirBlock) -> Self {
        let mut scan = Scan {
            aliases: PlaceAliases::new(),
            outlived: HashSet::new(),
        };
        scan.visit_block(body);
        let places = scan
            .aliases
            .sole_places()
            .filter(|(local, _)| !scan.outlived.contains(local))
            .map(|(local, place)| (local, *place))
            .collect();
        Self { places }
    }

    /// The field place `local` names, if it is an alias of one.
    pub(super) fn place_of(&self, local: LocalId) -> Option<BindingKey> {
        self.places.get(&local).copied()
    }

    /// Every alias of `place`, in no particular order.
    pub(super) fn locals_of(&self, place: BindingKey) -> impl Iterator<Item = LocalId> + '_ {
        self.places
            .iter()
            .filter(move |(_, p)| **p == place)
            .map(|(local, _)| *local)
    }
}

struct Scan {
    aliases: PlaceAliases<BindingKey>,
    /// The aliases whose field was stored into after they were bound: each
    /// names what the field used to hold.
    outlived: HashSet<LocalId>,
}

impl Scan {
    /// A store into `place`: every alias bound to it so far outlives what the
    /// field now holds.
    fn note_refill(&mut self, place: BindingKey) {
        let outlived: Vec<LocalId> = self
            .aliases
            .sole_places()
            .filter(|(_, bound)| **bound == place)
            .map(|(local, _)| local)
            .collect();
        self.outlived.extend(outlived);
    }

    /// The field place a `let` initialiser binds its local to: a field read,
    /// or a local whose every write so far named one.
    fn place_named_by(&self, init: &HirExpr) -> Option<BindingKey> {
        match init.peel_transparent().as_place()? {
            PlaceRef::Field(field) => {
                field_path_of(&field.receiver, field.origin, field.index).map(|path| path.place)
            }
            PlaceRef::Local(source) => self.aliases.sole_place(*source).copied(),
            PlaceRef::SafeField(_)
            | PlaceRef::Param(_)
            | PlaceRef::Global(_)
            | PlaceRef::ScopedPath { .. }
            | PlaceRef::SelfExpr
            | PlaceRef::Index(_)
            | PlaceRef::TupleAccess { .. } => None,
        }
    }
}

impl AliasWalk for Scan {
    type Place = BindingKey;

    fn aliases(&mut self) -> &mut PlaceAliases<BindingKey> {
        &mut self.aliases
    }

    fn diagnostics(&mut self) -> Option<&mut Vec<SemanticError>> {
        None
    }
}

impl HirVisit for Scan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let place = decl
                .init
                .as_ref()
                .and_then(|init| self.place_named_by(init));
            self.aliases.rebind(decl.local, place.into_iter().collect());
        }
        self.walk_tracked_stmt(stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.walk_tracked_expr(expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Local(id) => self.aliases.rebind(*id, Vec::new()),
            HirLValue::Field {
                receiver,
                origin,
                index,
                ..
            } => {
                if let Some(path) = field_path_of(receiver, *origin, *index) {
                    self.note_refill(path.place);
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
    use crate::tests::{accepts, refusals};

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
    var h : Cell = new Cell();
    var a : i32[] = h.buf;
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
    var h : Cell = new Cell();
    var a : i32[] = h.buf;
    var b : i32[] = a;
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
    var h : Cell = new Cell();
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
    var h : Cell = new Cell();
    var old : i32[] = h.buf;
    h.buf = new i32[2];
    drop old;
    return h.buf[0];
}
"#;

    /// `a` names the field until it is rebound to a fresh buffer, so `b`, bound
    /// from `a` after that, names the fresh buffer: dropping it leaves the field
    /// readable.
    const ALIAS_FROM_A_REBOUND_ALIAS_IS_DROPPED: &str = r#"
class Cell {
    pub buf : i32[];

    constructor() {
        self.buf = new i32[2];
    }
}

fn main() : i32 {
    var h : Cell = new Cell();
    var a : i32[] = h.buf;
    a = new i32[2];
    let b : i32[] = a;
    drop b;
    return h.buf[0];
}
"#;

    /// The classes the hand-over programs below share: an enum and an object,
    /// each held in a field of `Holder`, and a consumer of each.
    const HOLDER_AND_CONSUMERS: &str = r#"
class Node {
    pub v : i32;

    constructor(v : i32) {
        self.v = v;
    }
}

enum Slot { Empty, Full(Node) }

class Holder {
    pub s : Slot;
    pub n : Node;

    constructor() {
        self.s = Slot::Full(new Node(1));
        self.n = new Node(2);
    }
}

fn takeSlot(own s : Slot) : i32 {
    return match s { Slot::Full(n) => n.v, Slot::Empty => 0 };
}

class Wrap {
    pub w : Node;

    constructor(own n : Node) {
        self.w = n;
    }
}

fn takeNode(own n : Node) : i32 {
    return n.v;
}
"#;

    /// A source whose `main` runs `body` over a fresh `Holder`.
    fn holder_program(body: &str) -> String {
        format!(
            "{HOLDER_AND_CONSUMERS}\nfn main() : i32 {{\n    var h : Holder = new Holder();\n{body}\n    return 0;\n}}\n"
        )
    }

    #[test]
    fn test_field_alias_of_an_enum_handed_to_an_own_parameter_is_e0502() {
        assert_refused_only_with(
            &holder_program("    let c : Slot = h.s;\n    let r : i32 = takeSlot(c);"),
            ErrorCode::E0502,
        );
    }

    #[test]
    fn test_field_alias_of_an_object_handed_to_an_own_constructor_is_e0502() {
        assert_refused_only_with(
            &holder_program("    let c : Node = h.n;\n    let w : Wrap = new Wrap(own c);"),
            ErrorCode::E0502,
        );
    }

    #[test]
    fn test_field_alias_of_an_object_handed_to_an_own_parameter_is_e0502() {
        assert_refused_only_with(
            &holder_program("    let c : Node = h.n;\n    let r : i32 = takeNode(own c);"),
            ErrorCode::E0502,
        );
    }

    #[test]
    fn test_field_alias_of_an_object_stored_into_an_owning_field_is_e0502() {
        assert_refused_only_with(
            &holder_program(
                "    let c : Node = h.n;\n    var w : Wrap = new Wrap(new Node(3));\n    w.w = c;",
            ),
            ErrorCode::E0502,
        );
    }

    /// Two hops through locals still name the field.
    #[test]
    fn test_field_alias_chain_handed_to_an_own_parameter_is_e0502() {
        assert_refused_only_with(
            &holder_program(
                "    let a : Slot = h.s;\n    let b : Slot = a;\n    let r : i32 = takeSlot(b);",
            ),
            ErrorCode::E0502,
        );
    }

    /// Reading the alias hands nothing on: the valid twin of the refusals above.
    /// A store the alias follows leaves it naming what the store put there, as
    /// a constructor body spliced into its caller does.
    #[test]
    fn test_field_alias_bound_after_its_field_is_refilled_handed_on_is_e0502() {
        assert_refused_only_with(
            &holder_program(
                "    h.n = new Node(3);
    let c : Node = h.n;
    let r : i32 = takeNode(own c);",
            ),
            ErrorCode::E0502,
        );
    }

    #[test]
    fn test_field_alias_of_an_enum_only_read_is_accepted() {
        let source = holder_program("    let c : Slot = h.s;\n    let d : Node = h.n;");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    /// A field the body refills holds a value of its own, so the alias taken
    /// before the refill is the old value's only name, and handing it on
    /// leaves one releaser.
    #[test]
    fn test_field_alias_handed_on_after_its_field_is_refilled_is_accepted() {
        let source = holder_program(
            "    let c : Node = h.n;\n    h.n = new Node(3);\n    let w : Wrap = new Wrap(own c);",
        );
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    #[test]
    fn test_field_alias_bound_from_a_rebound_alias_is_dropped_is_accepted() {
        assert!(
            accepts(ALIAS_FROM_A_REBOUND_ALIAS_IS_DROPPED),
            "{:?}",
            refusals(ALIAS_FROM_A_REBOUND_ALIAS_IS_DROPPED)
        );
    }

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
