//! The `Future<T>` fields every store into which is a launch proven to hand its
//! value over — the proof a field read leans on, since a handle read from a
//! field names no launch the reading function can see.
//!
//! A field qualifies when it is written somewhere and every write, anywhere in
//! the program, is a handle [`AwaitedValues::hands_over`] proves in the
//! function that performs it: a launch at the site, or a local every write of
//! which is one. The holder's awaiter then owns the value exactly as the
//! launcher of a local handle does. A `Future` is consumed once, so no second
//! owner can appear, and the holder's exit cancel of a handle already consumed
//! releases nothing.
//!
//! Which way it errs: a doubt leaves the field unproven, a value nobody
//! releases. The doubts are a store from a parameter, a field or a call, a
//! compound update or an address taken, a class somebody extends (its fields
//! are keyed by the receiver's static type, so a subclass access names the
//! slot under another key), a class whose layout is not written here, and a
//! machine frame, whose fields the runtime fills when it creates the coroutine.
//!
//! Entry: the whole program, read-only, and the per-callee proofs built without
//! this fact — a store of one field's handle into another is not proven.
//! Exit: [`FutureFieldLaunches`], which borrows nothing.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};

use super::awaited::AwaitedValues;
use super::proofs::ResultProofs;

/// The `Future<T>` fields whose every store is a proven launch.
#[derive(Default)]
pub(crate) struct FutureFieldLaunches {
    proven: HashSet<FieldSlot>,
}

impl FutureFieldLaunches {
    /// Every `Future<T>` field of `program`, judged by the stores into it.
    ///
    /// `proofs` must be built from verdicts that carry no field fact yet: the
    /// stores are judged without it, so the answer is the least one.
    pub(crate) fn compute(program: &HirProgram, proofs: ResultProofs<'_>) -> Self {
        let candidates = candidate_slots(program);
        if candidates.is_empty() {
            return Self::default();
        }
        let mut stored = HashSet::new();
        let mut unproven = HashSet::new();
        for f in program.functions.iter().filter(|f| f.holds_a_body()) {
            let mut body = BodyStores {
                function: f,
                candidates: &candidates,
                proofs,
                awaited: None,
                stored: HashSet::new(),
                unproven: HashSet::new(),
            };
            walk_hir_function(&mut body, f);
            stored.extend(body.stored);
            unproven.extend(body.unproven);
        }
        Self {
            proven: stored.difference(&unproven).copied().collect(),
        }
    }

    /// `true` when every store into the field `field` reads is a proven launch.
    pub(super) fn proven(&self, field: &HirFieldExpr) -> bool {
        self.proven.contains(&FieldSlot {
            origin: field.origin,
            index: field.index,
        })
    }
}

/// The `Future<T>` fields whose storage a field key names exactly once and
/// that only the program's own bodies write.
fn candidate_slots(program: &HirProgram) -> HashSet<FieldSlot> {
    let extended: HashSet<TypeId> = program
        .types
        .iter()
        .filter_map(|(id, _)| program.class_base(*id))
        .collect();
    let frames: HashSet<TypeId> = program
        .functions
        .iter()
        .filter_map(|f| f.machine_frame())
        .collect();
    let inherited_len = |id: TypeId| program.type_def(id).declared_fields().len();
    let mut slots = HashSet::new();
    for (id, def) in &program.types {
        if frames.contains(id) {
            continue;
        }
        let first_own = match def {
            HirTypeDef::Class { base, facts, .. } => {
                let ours = facts.origin.layout_is_mutable_here();
                if extended.contains(id) || !ours {
                    continue;
                }
                base.map(inherited_len).unwrap_or(0)
            }
            HirTypeDef::Struct { .. } => 0,
            HirTypeDef::Exception { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Alias { .. } => continue,
        };
        let futures = def
            .declared_fields()
            .iter()
            .enumerate()
            .skip(first_own)
            .filter(|(_, field)| field.ty.peel_nullable().is_future_handle());
        for (index, _) in futures {
            slots.insert(FieldSlot {
                origin: *id,
                index: index as u32,
            });
        }
    }
    slots
}

/// Walks one body, recording each store into a candidate slot and whether it
/// is a proven launch.
struct BodyStores<'a> {
    function: &'a HirFunction,
    candidates: &'a HashSet<FieldSlot>,
    proofs: ResultProofs<'a>,
    /// The consuming proof of `function`, built on the first store that needs
    /// it: most bodies store into no handle field.
    awaited: Option<AwaitedValues<'a>>,
    stored: HashSet<FieldSlot>,
    unproven: HashSet<FieldSlot>,
}

impl BodyStores<'_> {
    /// `slot` receives `value` — `None` when the new content is not an operand
    /// the proof can read.
    fn note(&mut self, slot: FieldSlot, value: Option<&HirExpr>) {
        if !self.candidates.contains(&slot) {
            return;
        }
        self.stored.insert(slot);
        let proven = value.is_some_and(|value| {
            self.awaited
                .get_or_insert_with(|| AwaitedValues::of(self.function, self.proofs))
                .hands_over(value)
        });
        if !proven {
            self.unproven.insert(slot);
        }
    }
}

impl HirVisit for BodyStores<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(write) = expr.field_write() {
            self.note(write.slot(), write.stored);
        }
        if let HirExprKind::StructInit(init) = &expr.kind {
            for field in &init.fields {
                let slot = FieldSlot {
                    origin: init.ty,
                    index: field.index,
                };
                self.note(slot, Some(&field.value));
            }
        }
        walk_hir_expr(self, expr);
    }
}
