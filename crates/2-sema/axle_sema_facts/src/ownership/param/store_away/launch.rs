//! A task launched with a parameter keeps it past the launching call.
//!
//! The launched body reads its arguments for its whole run, so a borrowed
//! parameter handed to a `spawn` outlives the call exactly as one parked in a
//! field does. Left at `Nothing`, the caller's teardown frees an object the task
//! still reads.
//!
//! The rung is `Retained`, never `Sole`: the task does not take possession of a
//! value this body only borrowed, and consuming the caller's binding on that
//! claim would reject valid programs. A leak at the caller is the price of the
//! direction — the other reading is a use after free under a live task.

use std::collections::BTreeSet;

use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;

use super::{Keep, Scan};

impl Scan<'_> {
    /// Record that the parameters `args` carry are read by a task that outlives
    /// this call.
    ///
    /// Three kinds of argument are not held here: a `Shared<T>`, whose launch
    /// raises its own count; a stdlib handle, left open for the task by the
    /// launch handover; and a type with no storage behind it.
    pub(super) fn note_launch(&mut self, args: &[HirExpr]) {
        for arg in args {
            if !self.launch_keeps(&arg.ty) {
                continue;
            }
            let mut carried = BTreeSet::new();
            self.params_carried_by(arg, &mut carried);
            for p in carried {
                self.mark_stored(p, Keep::Retained);
            }
        }
    }

    /// Whether a launch argument of type `ty` is storage the caller still owns
    /// while the task reads it.
    fn launch_keeps(&self, ty: &HirType) -> bool {
        if ty.is_strong_refcounted() {
            return false;
        }
        let names_handle = ty
            .sole_owned_class_id()
            .is_some_and(|id| self.program.stdlib_handle_teardowns.contains_key(&id));
        !names_handle && Keep::of_stored_type(ty, self.program).retains()
    }
}
