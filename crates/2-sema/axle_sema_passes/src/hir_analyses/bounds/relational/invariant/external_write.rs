//! External-write soundness for class-invariant verification.
//!
//! The assume-guarantee fixpoint in [`crate::hir_analyses::relational::invariant`] only proves an invariant
//! from the methods it can *model*. Any store to a participating field the
//! fixpoint never saw makes that invariant untrustworthy — and a consumed
//! invariant that no longer holds elides an out-of-bounds `keys[h & mask]` read.
//! This module names those unseen writes so the caller can drop the affected
//! edges. Entry point: [`FieldWrites::build`], asked per class through
//! [`FieldWrites::externally_written_fields`]; it reports the field indices,
//! never mutates the program.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirBlock;

/// Every field store in the program, read once and asked once per class.
///
/// Each class's question needs the same walk over every function — only the
/// class it filters on differs — so the walk is made once, keeping each store
/// with its field's class and the class whose verifier models the writer.
pub(crate) struct FieldWrites {
    /// Field class → `(the class that models the writer, field index)`.
    by_class: HashMap<TypeId, Vec<(Option<TypeId>, FieldIndex)>>,
}

impl FieldWrites {
    /// Walk every user function once.
    pub(crate) fn build(program: &HirProgram) -> Self {
        let mut by_class: HashMap<TypeId, Vec<(Option<TypeId>, FieldIndex)>> = HashMap::new();
        for f in program.iter_user_functions() {
            // Scan every method the verifier skips — a same-class one it models needs
            // no scan, but an `extern "C"` (no body) or machine mutator does. Only a
            // function with a **receiver** is modelled as writing its class's `self`:
            // a `static fn`'s `Param(0)` is an ordinary object, so a store through it
            // is an *external* write the verifier never follows — leaving it modelled
            // would let an invariant it breaks survive to elide an access.
            let modelled_by = f
                .kind
                .class()
                .filter(|_| f.receiver_param().is_some() && f.is_source_body());
            let mut stores = HashSet::new();
            collect_stores(&f.body, &mut stores);
            for FieldSlot {
                origin: class,
                index,
            } in stores
            {
                by_class
                    .entry(class)
                    .or_default()
                    .push((modelled_by, index));
            }
        }
        FieldWrites { by_class }
    }

    /// The `class` field indices stored by any function the per-method
    /// verification **never checks** — every function *not* belonging to
    /// `class`, **plus** a same-class method
    /// [`crate::hir_analyses::relational::invariant::class_invariants`] skips,
    /// which is every body [`axle_hir::program::HirFunction::is_source_body`] refuses.
    /// Those are dropped from the verified method set, so their field rebinds
    /// are as unverified as a sibling class's store and must drop any invariant
    /// edge naming the field. Without it, a machine cut from
    /// `clear() { self.cap = 0; self.mask = -1 }` is seen by neither the verifier (machine) nor a
    /// same-class scan, so `mask == cap - 1` survives and its consumer elides
    /// the out-of-bounds `keys[h & mask]` read.
    pub(crate) fn externally_written_fields(&self, class: TypeId) -> HashSet<FieldIndex> {
        self.by_class
            .get(&class)
            .into_iter()
            .flatten()
            .filter(|&&(modelled_by, _)| modelled_by != Some(class))
            .map(|&(_, index)| index)
            .collect()
    }
}

/// Collect into `out` every `(class, field index)` stored anywhere in `body` —
/// a direct `self.<field> = …` / `op=` / `++` on a receiver whose static type is
/// `class` (read off `HirLValue::Field.origin`), **and** any `&obj.<field>` whose
/// address is taken: an aliased pointer can store through the field
/// (`let p = &obj.mask; *p = huge`) out of sight of a direct-store scan, so — as
/// on the internal path (`extract.rs`'s `AddrOf ⇒ barrier`) — taking the address
/// is treated as a write. An element store through the field (`self.keys[i] = v`,
/// a `HirLValue::Index`) is not a rebind and is ignored.
fn collect_stores(body: &HirBlock, out: &mut HashSet<FieldSlot>) {
    out.extend(body.field_slot_writes().all());
}
