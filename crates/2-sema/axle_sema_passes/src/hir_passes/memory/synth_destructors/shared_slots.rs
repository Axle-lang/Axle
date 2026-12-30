//! Which array fields may hold an object that another owner holds too.
//!
//! Pipeline role: run once over the whole program before the destructors are
//! synthesised, and read by [`super::plan`] (the destructor's element walk) and
//! by `drop_insertion`'s field plan (the release of a displaced array). Entry: a
//! complete [`HirProgram`] and its ownership facts. Exit: the `(type, field
//! index)` pairs whose per-slot walk would release an object twice.
//!
//! # Why the type cannot answer
//!
//! A destructor releases every object the slots of an array field hold, then
//! frees the buffer of a `T[]`. That is one release per object only while the
//! field is the object's sole holder; `self.b[0] = self.a[0]` parks one pointer
//! in two fields, and both walks then run `__dtor` and `free` on it — in a
//! program with no `unsafe`. A slot's pointer is a run-time value, so no static
//! claim can name the second holder: the arity has to be proven about what the
//! program does with the field.
//!
//! An object gains a second holder two ways. It may be **stored** into the slot
//! while another owner keeps it, which this module reads. Or it may **leave**
//! the slot for a callee or another holder, which [`slot_departures`] reads.
//!
//! # The rule, and which way it errs
//!
//! A field is listed when any store into one of its elements, or into the whole
//! of a `T[N]`, writes something other than a unique owner: an allocation made
//! here, a `null`, a clean single-owner temp, a call whose callee hands its
//! result over (the answer `drop_insertion` and `object_sharing` read, through
//! `CalleeReturns`), or an `own` / container-consumed parameter this store is
//! the only reader of. A listed field keeps its buffer release and abandons its
//! objects. That is a leak, measurable and memory-safe; the opposite error frees
//! what another holder still reads. The decision journal has a line for each
//! store that lists one.
//!
//! ```text
//!  t.nodes = [made(1), new Node(2)]      each slot has its only holder
//!  Pair { nodes: [a, b] }                `a` and `b` are still released by name: listed
//!  Pair { nodes: all }                   the array was filled out of sight:      listed
//! ```
//!
//! A `T[N]` is copied into the field slot by slot, so the literal that fills it
//! is judged element by element. A `T[]` moves whole, with its buffer, and only
//! the stores into its elements are.
//!
//! A store that reaches the buffer through a local alias (`let a = self.items;
//! a[0] = x;`) names no field and is not seen here.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue, StorageOrigin};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::ownership::clean_move_ins::CleanMoveIns;
use axle_sema_facts::ownership::provenance::{MoveInPremises, Premises};
use axle_sema_facts::ownership::sole_use_params::SoleUseParams;

use crate::hir_passes::drop_insertion::{slot_departures, CalleeReturns};

/// The array fields of `program` some store fills with a value that is not a unique
/// owner.
pub(crate) fn fields_with_shared_slots(
    program: &HirProgram,
    clean_move_ins: &CleanMoveIns,
    callees: CalleeReturns<'_>,
) -> HashSet<FieldSlot> {
    let mut shared = HashSet::new();
    let no_local = HashSet::new();
    for f in program.iter_user_functions() {
        // A collection's instantiated mutator stores its element parameter by
        // contract: the call site hands over a sole owner (`container_acquire`),
        // and the carried body is not ownership-checked.
        if f.carried_body {
            continue;
        }
        let own_params = SoleUseParams::owned_or_consumed(f);
        let mut scan = Scan {
            program,
            function: f.id,
            stored_values: MoveInPremises {
                clean_temps: clean_move_ins.in_body(f),
                own_params: own_params.ids(),
                literals: callees,
            },
            literal_elements: MoveInPremises {
                clean_temps: &no_local,
                own_params: own_params.ids(),
                literals: callees,
            },
            shared: &mut shared,
        };
        walk_hir_function(&mut scan, f);
    }
    for departure in slot_departures(program, callees) {
        shared.insert(departure.field);
        let name = field_name(program, departure.field);
        journal_shared_slot(departure.function, departure.value, move || {
            format!("the slots of `{name}`: an object read out of one is given to another owner")
        });
    }
    shared
}

fn field_name(program: &HirProgram, field: FieldSlot) -> String {
    program.type_def(field.origin).field_path(field.index)
}

/// Say that the value `node` of `function` costs a field the release of its objects.
fn journal_shared_slot(function: FunctionId, node: HirNodeId, detail: impl FnOnce() -> String) {
    record(move || Decision {
        pass: "synth_destructors",
        function: Some(function),
        node: Some(node),
        subject: Subject::NameRelease,
        outcome: Outcome::Declined(Blocker::SlotMayHaveAnotherOwner),
        detail: detail(),
    });
}

/// One function's walk: every store into a field's slots whose value has, or may have,
/// another owner.
struct Scan<'a> {
    program: &'a HirProgram,
    function: FunctionId,
    /// Judges a value stored into one slot.
    stored_values: MoveInPremises<'a, CalleeReturns<'a>>,
    /// Judges a value a literal puts in a slot. No local is given up there: the drop
    /// walk still releases it under its own name.
    literal_elements: MoveInPremises<'a, CalleeReturns<'a>>,
    shared: &'a mut HashSet<FieldSlot>,
}

impl HirVisit for Scan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            self.note_slot_store(&assign.target, &assign.value);
        }
        if let HirExprKind::StructInit(literal) = &expr.kind {
            for field in &literal.fields {
                let slot = FieldSlot {
                    origin: literal.ty,
                    index: field.index,
                };
                self.note_whole_array(slot, &field.value);
            }
        }
        if let Some(write) = expr.field_write() {
            if let Some(value) = write.stored {
                self.note_whole_array(write.slot(), value);
            }
        }
        walk_hir_expr(self, expr);
    }
}

impl Scan<'_> {
    /// List the field `target` is a slot of when `value` is not a unique owner.
    fn note_slot_store(&mut self, target: &HirLValue, value: &HirExpr) {
        let HirLValue::Index { receiver, .. } = target else {
            return;
        };
        if let HirExprKind::Field(field) = &receiver.enclosing_array().kind {
            let has_one_holder = match value.ty.is_static_array() {
                true => self.is_filled_with_sole_owners(value),
                false => self.stored_values.provenance_of(value).moves_in(),
            };
            if !has_one_holder {
                self.list(field.slot(), value);
            }
        }
    }

    /// List `field` when `value`, a `T[N]` it receives whole, may bring in an object
    /// another owner holds.
    fn note_whole_array(&mut self, field: FieldSlot, value: &HirExpr) {
        if value.ty.is_static_array() && !self.is_filled_with_sole_owners(value) {
            self.list(field, value);
        }
    }

    /// Whether every slot of `array` receives a value nothing else holds.
    ///
    /// Only a literal shows what it puts in each slot, a row being a literal in turn.
    fn is_filled_with_sole_owners(&self, array: &HirExpr) -> bool {
        let StorageOrigin::ArrayLiteral(elements) = array.peel_casts().storage_origin() else {
            return false;
        };
        elements
            .iter()
            .all(|element| match element.ty.is_static_array() {
                true => self.is_filled_with_sole_owners(element),
                false => self.literal_elements.provenance_of(element).moves_in(),
            })
    }

    /// Withhold the objects of `field`, and say which store cost them their release.
    fn list(&mut self, field: FieldSlot, value: &HirExpr) {
        self.shared.insert(field);
        if !value.ty.can_carry_storage() {
            return;
        }
        journal_shared_slot(self.function, value.id, || {
            let name = field_name(self.program, field);
            format!("the slots of `{name}`: this store may bring in an object another owner holds")
        });
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::verdict::{ArrayElementCleanup, HirFunctionKind};

    use axle_hir::stmt::HirStmtKind;

    use crate::tests::{analyze_code, analyze_code_recovering};

    use super::*;

    const ITEM: &str = "class Item {
    pub v : i32;
    Item(v : i32) { self.v = v; }
    drop() { self.v = 0; }
}
";

    /// The element cleanup of the first field array `class`'s destructor frees.
    fn element_cleanup(program: &HirProgram, class: &str) -> ArrayElementCleanup {
        let id = program
            .types
            .iter()
            .find(|(_, def)| def.name() == class)
            .map(|(id, _)| *id)
            .expect("the fixture declares the class");
        program
            .functions
            .iter()
            .find(|f| matches!(f.kind, HirFunctionKind::Destructor { class, .. } if class == id))
            .expect("the class gets a destructor")
            .body
            .stmts
            .iter()
            .find_map(|stmt| match &stmt.kind {
                HirStmtKind::FreeArray {
                    element_cleanup, ..
                } => Some(element_cleanup.clone()),
                _ => None,
            })
            .expect("the destructor frees the field array")
    }

    /// A call whose callee hands its result over fills the slot with a unique
    /// owner, as an allocation written in place does: the destructor walks the
    /// slots.
    #[test]
    fn test_shared_slots_store_of_a_fresh_call_result_keeps_the_element_walk() {
        let source = format!(
            "{ITEM}
fn make(v : i32) : Item {{ return new Item(v); }}
class Holder {{
    items : Item[] = new Item[2];
    pub fn fill(mut self, at : i64, v : i32) : void {{ self.items[at] = make(v); }}
}}
"
        );
        let program = analyze_code(&source).expect("the fixture compiles");
        assert!(matches!(
            element_cleanup(&program, "Holder"),
            ArrayElementCleanup::DtorThenFree(_)
        ));
    }

    /// A call that may hand back an object another slot still holds is not a
    /// unique owner: the destructor frees the buffer and abandons the objects.
    #[test]
    fn test_shared_slots_store_of_an_aliasing_call_result_abandons_the_elements() {
        let source = format!(
            "{ITEM}
fn first(items : Item[]) : Item {{ return items[0]; }}
class Holder {{
    items : Item[] = new Item[2];
    pub fn fill(mut self) : void {{ self.items[1] = first(self.items); }}
}}
"
        );
        let (program, _refused) = analyze_code_recovering(&source);
        assert_eq!(
            element_cleanup(&program, "Holder"),
            ArrayElementCleanup::None
        );
    }

    const PAIR: &str = "struct Pair { items : Item[2] }
class Hold { pub items : Item[2]; Hold(own given : Item) { self.items = [given, make(2)]; } }
fn make(v : i32) : Item { return new Item(v); }
@inline(never)
fn first(items : Item[]) : Item { return items[0]; }
";

    /// Whether the destructor of `class` releases the slots of its `T[N]` field.
    fn releases_its_slots(uses: &str, class: &str) -> bool {
        let (program, _refused) = analyze_code_recovering(&format!("{ITEM}{PAIR}{uses}"));
        let field = FieldSlot {
            origin: program
                .types
                .iter()
                .find(|(_, def)| def.name() == class)
                .map(|(id, _)| *id)
                .expect("the fixture declares the class"),
            index: FieldIndex::new(0),
        };
        !program.ownership_proofs.slots_may_be_shared(field)
    }

    #[test]
    fn test_shared_slots_a_static_array_filled_with_sole_owners_is_released() {
        let fills = [
            "fn f() : i32 { let p = Pair { items: [make(1), new Item(2)] }; return p.items[0].v; }",
            "fn f(own a : Item) : i32 { let p = Pair { items: [a, make(2)] }; return p.items[0].v; }",
            "fn f() : i32 { var p = Pair { items: [make(1), make(2)] };
                p.items = [make(3), make(4)]; p.items[1] = make(5); return p.items[1].v; }",
        ];
        for fill in fills {
            assert!(releases_its_slots(fill, "Pair"), "{fill}");
        }
    }

    /// One store anywhere in the program is enough: the destructor is the type's.
    #[test]
    fn test_shared_slots_a_static_array_that_may_hold_another_owners_object_is_left() {
        let fills = [
            "fn f() : i32 { let a = make(1); let p = Pair { items: [a, make(2)] }; return a.v; }",
            "fn f() : i32 { let all = [make(1), make(2)]; let p = Pair { items: all }; return 0; }",
            "fn f(all : Item[]) : i32 { let p = Pair { items: [make(1), first(all)] }; return 0; }",
            "fn f() : i32 { var p = Pair { items: [make(1), make(2)] };
                let q = Pair { items: [make(3), make(4)] }; p.items = q.items; return 0; }",
            "fn f() : i32 { var p = Pair { items: [make(1), make(2)] };
                let q = Pair { items: [make(3), make(4)] }; p.items[0] = q.items[1]; return 0; }",
        ];
        for fill in fills {
            assert!(!releases_its_slots(fill, "Pair"), "{fill}");
        }
    }

    #[test]
    fn test_shared_slots_a_constructor_fills_its_static_array_with_what_it_was_given() {
        let kept = "fn f() : i32 { let h = new Hold(make(1)); return h.items[0].v; }";
        assert!(releases_its_slots(kept, "Hold"));
    }
}
