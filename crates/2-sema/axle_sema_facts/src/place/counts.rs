//! The one read door onto a buffer's element count: what a body may conclude
//! from `HirLocal::static_buf_count`.
//!
//! `static_buf_count` is stamped by `hir_builder::stmt::var_decl` from the
//! **declaring** initialiser and never rewritten. It names the first buffer a
//! local held, which is the buffer the local holds only while nothing re-binds
//! it:
//!
//! ```text
//! let a : i32[] = new i32[64];   // static_buf_count = Some(64)
//! a = new i32[4];                // still Some(64)
//! ```
//!
//! The stale value is wrong in the one direction that matters: it is *larger*
//! than the length the local now has, so a range proven "within the buffer" by
//! it is not, and the guard-free rewrite that rests on the proof — a
//! `@llvm.memset` for the array idioms, a bounds precheck the vector loop
//! omits, a `Const` length source — runs past the end. Every reader of the
//! field therefore comes through [`BufferCounts`], which refuses that count: a
//! re-bound local answers [`BufferCount::Rebound`], never a number.
//!
//! A parameter's count is read the same way. `HirFunction::entry_buffer_counts`
//! is what every caller passes, true at entry only:
//! [`BufferCounts::of_function`] refuses it for a parameter the body re-binds
//! or takes the address of, as it refuses a local's.
//!
//! A `T[N]` keeps its count whatever is written: its length is its type's, so it is
//! only ever given another array of `N`. It is laid out in place, with no header the
//! refusal could fall back on.
//!
//! Entry: a function body and its locals, at any point of the pipeline. Exit:
//! a [`BufferCount::Trusted`] count names a buffer the binding still holds.
//!
//! # Which way it errs
//!
//! Refusing a count that was in fact stable costs a compile-time length: the
//! consumer falls back to the runtime header it would have used anyway, or
//! leaves the loop scalar. Admitting a stale one un-guards a real overrun.
//! Every write form therefore counts, through [`HirBlock::binding_writes`], whose
//! "which expressions write" answer is [`axle_hir::expr::HirExprKind::write`]'s
//! exhaustive match, so a new place kind breaks that build rather than reading
//! here as "not a write".

use std::collections::{BTreeMap, HashMap, HashSet};

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::verdict::HirLenSource;

use axle_hir::expr::HirExprKind;
use axle_hir::program::{HirFunction, HirLocal};
use axle_hir::stmt::HirBlock;

/// What a body may conclude about one local's element count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferCount {
    /// The local still holds the buffer it was declared with, of this many
    /// elements.
    Trusted(u64),
    /// The local was declared with a counted buffer and the body re-binds it:
    /// the count belongs to the first buffer, and only the header of the buffer
    /// held now describes it.
    Rebound,
}

/// The declared counts of one body's locals, read against the body's writes.
#[derive(Clone, Debug, Default)]
pub struct BufferCounts {
    /// Every count a declaration fixed, whether or not the local kept it.
    declared: HashMap<LocalId, u64>,
    /// The locals the body re-binds to a buffer that may have another length.
    rebound: HashSet<LocalId>,
    /// The counts the function's caller grants its parameters at entry.
    granted: BTreeMap<ParamId, u64>,
    /// The parameters the body re-binds, as [`Self::rebound`].
    rebound_params: HashSet<ParamId>,
}

impl BufferCounts {
    /// The counts `locals` were declared with, against the writes of `body`.
    pub fn of(body: &HirBlock, locals: &[HirLocal]) -> Self {
        Self::with_declarations(body, locals, [])
    }

    /// [`Self::of`] over a whole function, plus the counts its caller grants
    /// its parameters ([`HirFunction::entry_buffer_counts`]).
    pub fn of_function(f: &HirFunction) -> Self {
        Self::of_function_with(f, [])
    }

    /// [`Self::of_function`], plus the counts a caller read off the
    /// declarations themselves, as [`Self::with_declarations`] takes them.
    pub fn of_function_with(
        f: &HirFunction,
        more: impl IntoIterator<Item = (LocalId, u64)>,
    ) -> Self {
        let mut counts = Self::with_declarations(&f.body, &f.locals, more);

        if f.entry_buffer_counts.is_empty() {
            return counts;
        }

        // An owned snapshot: a pass holds this door across its own mutable
        // borrow of the function's locals.
        counts.granted = f.entry_buffer_counts.clone();
        counts.rebound_params = f.body.binding_writes().params;
        for param in f.params.iter().filter(|param| param.ty.is_static_array()) {
            counts.rebound_params.remove(&param.id);
        }

        counts
    }

    /// [`Self::of`], plus the counts a caller read off the declarations
    /// themselves (a frame-resident `new T[k]`, an array literal). A count in
    /// `more` wins over the field: it is read off the same declaration, later.
    pub fn with_declarations(
        body: &HirBlock,
        locals: &[HirLocal],
        more: impl IntoIterator<Item = (LocalId, u64)>,
    ) -> Self {
        let mut declared: HashMap<LocalId, u64> = locals
            .iter()
            .filter_map(|l| l.static_buf_count.map(|count| (l.id, count)))
            .collect();
        declared.extend(more);

        let mut rebound = match declared.is_empty() {
            true => HashSet::new(),
            false => body.binding_writes().locals,
        };
        for local in locals.iter().filter(|local| local.ty.is_static_array()) {
            rebound.remove(&local.id);
        }
        Self {
            declared,
            rebound,
            ..Self::default()
        }
    }

    /// What the body may conclude about `local`'s count, or `None` when no
    /// declaration gave it one.
    pub fn count(&self, local: LocalId) -> Option<BufferCount> {
        let count = *self.declared.get(&local)?;
        Some(match self.rebound.contains(&local) {
            true => BufferCount::Rebound,
            false => BufferCount::Trusted(count),
        })
    }

    /// What the function may conclude about `param`'s count, or `None` when its
    /// caller granted none.
    pub fn param_count(&self, param: ParamId) -> Option<BufferCount> {
        let count = *self.granted.get(&param)?;
        Some(match self.rebound_params.contains(&param) {
            true => BufferCount::Rebound,
            false => BufferCount::Trusted(count),
        })
    }

    /// What the body may conclude about the buffer a bare `Local` or `Param`
    /// read names; `None` for any other receiver.
    pub fn receiver_count(&self, receiver: &HirExprKind) -> Option<BufferCount> {
        if let HirExprKind::Local(local) = receiver {
            return self.count(*local);
        }

        if let HirExprKind::Param(param) = receiver {
            return self.param_count(*param);
        }
        None
    }

    /// The length source an access through `receiver` ends with once the
    /// declared counts are folded in: a trusted count is that constant, and a
    /// re-bound buffer is read through its header, the count belonging to the
    /// first one. `None` when no count names the receiver, which then keeps
    /// what its type said.
    ///
    /// The one answer both the length-source completion and a pass running
    /// before it read, so a guard the completion will give an access is a
    /// guard the earlier pass already sees.
    pub fn len_source_of(&self, receiver: &HirExprKind) -> Option<HirLenSource> {
        Some(match self.receiver_count(receiver)? {
            BufferCount::Trusted(n) => HirLenSource::Const(n),
            BufferCount::Rebound => HirLenSource::Header,
        })
    }

    /// Whether no declaration in the body and no grant to a parameter carries a
    /// count at all.
    pub fn is_empty(&self) -> bool {
        self.declared.is_empty() && self.granted.is_empty()
    }

    /// The [`BufferCount::Trusted`] counts alone, as the `LocalId → element
    /// count` map a pass may prove ranges with.
    ///
    /// Only locals with a constant count (a `T[N]` / `new T[N]` binding) whose
    /// binding the body never re-binds appear; absent is what a consumer must
    /// read as "no length proven here".
    pub fn trusted(&self) -> HashMap<LocalId, u64> {
        self.declared
            .iter()
            .filter(|(local, _)| !self.rebound.contains(local))
            .map(|(local, count)| (*local, *count))
            .collect()
    }
}

#[cfg(test)]
mod tests;
