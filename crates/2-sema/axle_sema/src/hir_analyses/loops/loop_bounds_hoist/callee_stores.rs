//! What a callee body stores, judged for a loop that calls it.
//!
//! The region scan ([`super::scan`]) already refuses every body shape that
//! frees, releases or runs unknown code. What it leaves open, because a loop's
//! own stores are asked against its own keys, is a store whose *target* the
//! caller cannot see: a callee's field store lands in an object the loop may
//! read, and its element store in an array the loop may hold.
//!
//! A callee is admitted only when every store it makes is one of:
//!
//!   * **its own binding** — a `Local` or `Param`; arguments pass by value, so
//!     rebinding one never reaches the caller's binding;
//!   * **a scalar into a field of a class object** — it cannot move an array
//!     (an array lives behind a pointer slot, and a scalar is not one), and the
//!     slot it fills is reported so the caller asks its bounds and indices
//!     against it ([`stored_slots`]);
//!   * **a scalar into an element of an array-typed place** — the element is
//!     inside the buffer, and the buffer's `[capacity | length]` header is
//!     below it.
//!
//! Everything else is refused: a store through a pointer (`Deref`, or an index
//! or field on a raw pointer) can address any byte, an array header included;
//! a non-scalar field store may replace the array a field holds, or a struct
//! that holds one; and a `malloc` that supersedes a buffer is a `realloc` of a
//! block the caller may still name.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirType};

use super::keys::FieldSlot;

/// The field slots `body` stores scalars into, or `None` when any store or
/// allocation in it is of a shape the loop cannot survive.
pub(super) fn stored_slots(body: &HirBlock) -> Option<HashSet<FieldSlot>> {
    let mut stores = Stores {
        slots: HashSet::new(),
        refused: false,
    };
    stores.visit_block(body);
    (!stores.refused).then_some(stores.slots)
}

struct Stores {
    slots: HashSet<FieldSlot>,
    refused: bool,
}

impl Stores {
    /// File one store. `stored` is the type of the value written, or `None`
    /// for an increment, whose operand is numeric by construction.
    fn store(&mut self, target: &HirLValue, stored: Option<&HirType>) {
        let scalar = stored.is_none_or(HirType::is_value_primitive);
        match target {
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
            HirLValue::Field {
                receiver,
                index,
                origin,
                ..
            } => {
                if scalar && names_class_object(&receiver.ty) {
                    self.slots.insert(FieldSlot {
                        origin: *origin,
                        index: *index,
                    });
                } else {
                    self.refused = true;
                }
            }
            HirLValue::Index { receiver, .. } => {
                if !(scalar && receiver.ty.is_array()) {
                    self.refused = true;
                }
            }
            HirLValue::Deref(_) => self.refused = true,
        }
    }
}

/// Whether a field receiver is typed as a class object — the object itself or
/// one owning, shared or borrowed pointer to it. A raw pointer is not: it
/// carries no claim about the bytes behind it, so a store through it may
/// address anything.
fn names_class_object(ty: &HirType) -> bool {
    match ty {
        HirType::User(_) | HirType::TraitObject { .. } => true,
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::Borrow(inner)
        | HirType::ArenaRef(inner, _) => matches!(**inner, HirType::User(_)),
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::HeapWeak(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::TypeParam(_)
        | HirType::Error => false,
    }
}

impl HirVisit for Stores {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(a) = &expr.kind {
            self.store(&a.target, Some(&a.value.ty));
        } else if let HirExprKind::Compound(c) = &expr.kind {
            self.store(&c.target, Some(&c.value.ty));
        } else if let HirExprKind::IncDec(i) = &expr.kind {
            self.store(&i.target, None);
        } else if let HirExprKind::NewArray(m) = &expr.kind {
            self.refused |= m.supersedes.is_some();
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArithOp, ArrayCountCheck, ArraySize, CompoundOp, CopyBounds, DataInit,
        HirAllocStrategy, HirAssignExpr, HirCompoundExpr, HirIncDecExpr, HirNewArray, HirNodeId,
        HirReallocSource, HirStmt, HirStmtKind, IncDecOp, IndexSignedness, LocalId, ParamId,
        TypeId,
    };

    use super::*;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn local(ty: HirType) -> HirExpr {
        expr(ty, HirExprKind::Local(LocalId::new(1)))
    }

    fn class_ref() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(3))))
    }

    fn int_array() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
    }

    fn assign(target: HirLValue, value: HirExpr) -> HirBlock {
        let store = expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        );
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(store), Span::dummy())],
            Span::dummy(),
        )
    }

    fn field_of(receiver: HirType) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(local(receiver)),
            index: 2,
            origin: TypeId::new(3),
            bytes: AccessBytes::default(),
        }
    }

    fn element_of(receiver: HirType) -> HirLValue {
        HirLValue::Index {
            receiver: Box::new(local(receiver)),
            idx: Box::new(local(HirType::I32)),
            idx_signedness: IndexSignedness::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: AccessBytes::default(),
        }
    }

    fn int() -> HirExpr {
        expr(HirType::I32, HirExprKind::IntLiteral(1))
    }

    #[test]
    fn test_stored_slots_scalar_field_of_a_class_object_reports_its_slot() {
        let slots = stored_slots(&assign(field_of(class_ref()), int())).expect("admitted");
        assert_eq!(
            slots,
            HashSet::from([FieldSlot {
                origin: TypeId::new(3),
                index: 2
            }])
        );
    }

    #[test]
    fn test_stored_slots_own_binding_and_scalar_element_store_are_admitted() {
        let own = assign(HirLValue::Local(LocalId::new(1)), int());
        assert_eq!(stored_slots(&own), Some(HashSet::new()));
        let param = assign(HirLValue::Param(ParamId::new(0)), int());
        assert_eq!(stored_slots(&param), Some(HashSet::new()));
        let element = assign(element_of(int_array()), int());
        assert_eq!(stored_slots(&element), Some(HashSet::new()));
    }

    /// `self.data = grown` swaps the array every holder of the object reads.
    #[test]
    fn test_stored_slots_array_valued_field_store_is_refused() {
        let grown = local(int_array());
        assert_eq!(stored_slots(&assign(field_of(class_ref()), grown)), None);
    }

    /// `outer.inner = other` replaces a struct that may hold an array.
    #[test]
    fn test_stored_slots_struct_valued_field_store_is_refused() {
        let aggregate = local(HirType::User(TypeId::new(9)));
        assert_eq!(
            stored_slots(&assign(field_of(class_ref()), aggregate)),
            None
        );
    }

    /// A raw pointer claims nothing about its pointee: the store may land on
    /// an array header.
    #[test]
    fn test_stored_slots_scalar_field_store_through_a_raw_pointer_is_refused() {
        let raw = HirType::Ptr(Some(Box::new(HirType::User(TypeId::new(3)))));
        assert_eq!(stored_slots(&assign(field_of(raw), int())), None);
    }

    #[test]
    fn test_stored_slots_element_store_through_a_pointer_is_refused() {
        let flat = HirType::HeapOwned(Box::new(HirType::I32));
        assert_eq!(stored_slots(&assign(element_of(flat), int())), None);
        let raw = HirType::Ptr(Some(Box::new(HirType::U8)));
        assert_eq!(stored_slots(&assign(element_of(raw), int())), None);
    }

    #[test]
    fn test_stored_slots_array_valued_element_store_is_refused() {
        let rows = HirType::Array {
            elem: Box::new(int_array()),
            size: ArraySize::Dynamic,
        };
        assert_eq!(
            stored_slots(&assign(element_of(rows), local(int_array()))),
            None
        );
    }

    #[test]
    fn test_stored_slots_deref_store_is_refused() {
        let target = HirLValue::Deref(Box::new(local(HirType::Ptr(None))));
        assert_eq!(stored_slots(&assign(target, int())), None);
    }

    #[test]
    fn test_stored_slots_increment_of_an_element_is_admitted_and_through_a_pointer_refused() {
        let inc = |target| {
            let e = expr(
                HirType::I32,
                HirExprKind::IncDec(HirIncDecExpr {
                    target,
                    op: IncDecOp::PostInc,
                }),
            );
            HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(e), Span::dummy())],
                Span::dummy(),
            )
        };
        assert!(stored_slots(&inc(element_of(int_array()))).is_some());
        assert_eq!(
            stored_slots(&inc(HirLValue::Deref(Box::new(local(HirType::Ptr(None)))))),
            None
        );
    }

    /// A store nested in a branch is still a store of the body.
    #[test]
    fn test_stored_slots_refusal_is_found_under_a_nested_expression() {
        let nested = expr(
            HirType::I32,
            HirExprKind::Ternary(axle_hir::HirConditional {
                cond: Box::new(expr(HirType::Bool, HirExprKind::BoolLiteral(true))),
                then_expr: Box::new(int()),
                else_expr: Box::new(expr(
                    HirType::I32,
                    HirExprKind::Assign(HirAssignExpr {
                        target: HirLValue::Deref(Box::new(local(HirType::Ptr(None)))),
                        value: Box::new(int()),
                    }),
                )),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(nested), Span::dummy())],
            Span::dummy(),
        );
        assert_eq!(stored_slots(&body), None);
    }

    fn statement(e: HirExpr) -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(e), Span::dummy())],
            Span::dummy(),
        )
    }

    fn compound(target: HirLValue, value: HirExpr) -> HirBlock {
        statement(expr(
            HirType::Unit,
            HirExprKind::Compound(HirCompoundExpr {
                op: CompoundOp::Arith(ArithOp::Add),
                target,
                value: Box::new(value),
            }),
        ))
    }

    #[test]
    fn test_stored_slots_compound_scalar_field_store_reports_slot_and_pointer_store_is_refused() {
        let admitted = compound(field_of(class_ref()), int());
        assert_eq!(stored_slots(&admitted).map(|s| s.len()), Some(1));
        let raw = HirType::Ptr(Some(Box::new(HirType::User(TypeId::new(3)))));
        assert_eq!(stored_slots(&compound(field_of(raw), int())), None);
    }

    fn malloc(supersedes: Option<Box<HirReallocSource>>) -> HirBlock {
        statement(expr(
            int_array(),
            HirExprKind::NewArray(HirNewArray {
                elem: HirType::I32,
                count: Box::new(int()),
                strategy: HirAllocStrategy::LibcMalloc,
                runtime_check: ArrayCountCheck::None,
                count_ceiling: Default::default(),
                data_init: DataInit::default(),
                supersedes,
                confinement: Default::default(),
            }),
        ))
    }

    /// `realloc` extends or frees a block the caller may still name, with no
    /// `Free` statement left in the body to say so.
    #[test]
    fn test_stored_slots_realloc_of_an_existing_buffer_is_refused() {
        let source = HirReallocSource {
            old: Box::new(local(int_array())),
            preserved: Box::new(int()),
            copy_bounds: CopyBounds::Proven,
        };
        assert_eq!(stored_slots(&malloc(Some(Box::new(source)))), None);
        assert_eq!(stored_slots(&malloc(None)), Some(HashSet::new()));
    }
}
