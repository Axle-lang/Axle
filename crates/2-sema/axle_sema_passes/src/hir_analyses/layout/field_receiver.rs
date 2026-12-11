//! Per-field-read receiver storage — stamps `HirFieldExpr::receiver_storage`,
//! read by codegen's field read to pick between addressing the receiver where
//! it sits and lowering it as a value.
//!
//! A receiver is addressed in place when it is a struct stored inline in an
//! array element: `arr[i]` itself, or a struct-typed field chain rooted at one.
//! Every level above the index must be a `struct`: a class there is a pointer,
//! which the value path loads before addressing through it.
//!
//! Entry: every type is registered and the bodies are final. Exit: every
//! `Field` read carries its verdict; a node rebuilt after this pass reads
//! `Value`, which loads the receiver whole and is correct for any receiver.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::FieldReceiverStorage;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

/// Stamp every field read in the program.
pub(crate) fn run(program: &mut HirProgram) {
    let structs: HashSet<TypeId> = program
        .types
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| program.is_struct_type(*id))
        .collect();
    let mut stamper = ReceiverStorageStamper { structs };
    for function in program.functions.iter_mut() {
        stamper.visit_block(&mut function.body);
    }
    for lambda in program.lambdas.iter_mut() {
        stamper.visit_block(&mut lambda.body);
    }
}

struct ReceiverStorageStamper {
    structs: HashSet<TypeId>,
}

impl ReceiverStorageStamper {
    /// Post-order: a `Field` receiver already carries its own verdict, so the
    /// chain is answered one level at a time.
    fn storage_of(&self, receiver: &HirExpr) -> FieldReceiverStorage {
        let is_struct = matches!(&receiver.ty, HirType::User(id) if self.structs.contains(id));
        let in_element = matches!(&receiver.kind, HirExprKind::Index(_))
            || matches!(
                &receiver.kind,
                HirExprKind::Field(f) if f.receiver_storage == FieldReceiverStorage::InlineArrayElement
            );
        match is_struct && in_element {
            true => FieldReceiverStorage::InlineArrayElement,
            false => FieldReceiverStorage::Value,
        }
    }
}

impl HirVisitMut for ReceiverStorageStamper {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        if let HirExprKind::Field(f) = &mut expr.kind {
            let storage = self.storage_of(&f.receiver);
            f.set_receiver_storage(storage);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    use crate::tests::analyze_code;

    use super::*;

    /// Every field read's verdict in `pick`, outermost-last, keyed by the
    /// field index it reads.
    fn verdicts(src: &str) -> Vec<(u32, FieldReceiverStorage)> {
        struct Collect {
            verdicts: Vec<(u32, FieldReceiverStorage)>,
        }
        impl HirVisit for Collect {
            fn visit_expr(&mut self, expr: &HirExpr) {
                walk_hir_expr(self, expr);
                if let HirExprKind::Field(f) = &expr.kind {
                    self.verdicts.push((f.index, f.receiver_storage));
                }
            }
        }
        let program = analyze_code(src).expect("the fixture analyses");
        let pick = program
            .functions
            .iter()
            .find(|f| f.name == "pick")
            .expect("the fixture defines `pick`");
        let mut collect = Collect {
            verdicts: Vec::new(),
        };
        collect.visit_block(&pick.body);
        collect.verdicts
    }

    const NESTED: &str = r#"
struct Inner { a : i32; b : i32; }
struct Outer { inner : Inner; k : i32; }
class Boxed { pub inner : Inner; pub k : i32; }
fn pick(cells : Outer[4], boxes : Boxed[2], one : Outer, i : i32) : i32 {
    return cells[i].inner.b + cells[i].k + boxes[0].inner.a + one.inner.b;
}
fn main() : i32 { return 0; }
"#;

    /// `cells[i].inner.b` and `cells[i].k` address the element in place, a
    /// class element and a plain struct local do not.
    #[test]
    fn test_field_receiver_struct_element_chain_is_stamped_in_place() {
        use FieldReceiverStorage::{InlineArrayElement, Value};
        let seen = verdicts(NESTED);
        assert_eq!(
            seen,
            [
                (0, InlineArrayElement),
                (1, InlineArrayElement),
                (1, InlineArrayElement),
                (0, Value),
                (0, Value),
                (0, Value),
                (1, Value),
            ],
            "verdicts in post-order: {seen:?}"
        );
    }
}
