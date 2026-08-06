//! Per-method field-mutation detection for class-invariant verification.
//!
//! [`crate::hir_analyses::relational::invariant`]'s assume-guarantee fixpoint gates a candidate invariant
//! on which of its participating fields each method can change. Two channels
//! change a field out of the fixpoint's model and must be recognised, or a false
//! invariant survives to elide an out-of-bounds `keys[h & mask]` read:
//!
//! * a **rebind** `self.<idx> = …` / `op=` / `++` ([`rebound_fields`]) — a
//!   method with a non-empty rebind set is dataflow-verified rather than skipped;
//! * an **address escape** `&self.<idx>` ([`address_escaped_fields`]) — an opaque
//!   `*p = …` store channel `verify`'s barrier re-injection cannot follow, so the
//!   field can bear no trusted invariant at all.
//!
//! Both consult the self-alias set and treat any bare local/param receiver as a
//! possible `self` (an unseen alias, or another instance whose invariant is
//! assumed) — the same over-approximation the call-barrier path uses.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirLValue};

use crate::hir_analyses::relational::extract::{
    is_bare_binding, is_self_or_alias, self_alias_locals,
};

/// The field indices whose **address is taken** (`&self.<idx>`, or through a
/// self-alias / bare-binding receiver) anywhere in `fns` — the class's own
/// modelled methods. Taking a field's address hands out an opaque store channel
/// (`*p = …`) that `verify`'s barrier re-injection cannot account for, so — like
/// an external write — such a field can bear no trusted invariant. Mirrors the
/// `AddrOf ⇒ escape` handling on the external-write (`external_write.rs`) and
/// internal-barrier (`extract.rs`) paths, which this scan was the last to omit.
pub(super) fn address_escaped_fields(fns: &[&HirFunction]) -> HashSet<u32> {
    struct W<'a> {
        aliases: &'a HashSet<u32>,
        hit: HashSet<u32>,
    }
    impl HirVisit for W<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::AddrOf(inner) = &e.kind {
                if let HirExprKind::Field(fa) = &inner.kind {
                    if is_self_or_alias(&fa.receiver, self.aliases) || is_bare_binding(&fa.receiver)
                    {
                        self.hit.insert(fa.index);
                    }
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut hit = HashSet::new();
    for f in fns {
        let aliases = self_alias_locals(&f.body);
        let mut w = W {
            aliases: &aliases,
            hit: HashSet::new(),
        };
        for stmt in &f.body.stmts {
            walk_hir_stmt(&mut w, stmt);
        }
        if let Some(result) = &f.body.result {
            w.visit_expr(result);
        }
        hit.extend(w.hit);
    }
    hit
}

/// The subset of `fields` that `body` **rebinds** (`self.<idx> = …`,
/// `self.<idx> op= …`, `self.<idx>++`) — a store that can change the field's
/// value or, for a buffer, its length. An element store through the field
/// (`self.keys[slot] = v`) is **not** a rebind and does not count.
///
/// A store through a **self-alias** (`let r = self; r.mask = …`) or any bare
/// local/param receiver (a possible unseen alias, or *another instance* of the
/// class whose invariant is assumed) counts too: missing it leaves such a
/// mutator wrongly *skipped* by `verify` (assumed to preserve the invariant) —
/// a reproduced silent OOB. Consulting the alias set here mirrors the
/// call-barrier path (`contains_field_barrier`).
pub(super) fn rebound_fields(body: &axle_hir::HirBlock, fields: &HashSet<u32>) -> HashSet<u32> {
    let aliases = self_alias_locals(body);
    struct W<'a> {
        fields: &'a HashSet<u32>,
        aliases: &'a HashSet<u32>,
        hit: HashSet<u32>,
    }
    impl HirVisit for W<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            let target = match &e.kind {
                HirExprKind::Assign(a) => Some(&a.target),
                HirExprKind::Compound(c) => Some(&c.target),
                HirExprKind::IncDec(d) => Some(&d.target),
                _ => None,
            };
            if let Some(HirLValue::Field {
                receiver, index, ..
            }) = target
            {
                let could_be_self =
                    is_self_or_alias(receiver, self.aliases) || is_bare_binding(receiver);
                if could_be_self && self.fields.contains(index) {
                    self.hit.insert(*index);
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut w = W {
        fields,
        aliases: &aliases,
        hit: HashSet::new(),
    };
    for stmt in &body.stmts {
        walk_hir_stmt(&mut w, stmt);
    }
    // The block's tail expression too — sema parks a method's last statement
    // (`self.len = self.len + 1`) in `body.result`, not `body.stmts`. Missing it
    // would leave a field-rebinding method unverified, so a *false* candidate
    // over that field (`len <= 0`, true only at the constructor) could survive —
    // an unsound invariant. Verification must see every rebind.
    if let Some(result) = &body.result {
        w.visit_expr(result);
    }
    w.hit
}
