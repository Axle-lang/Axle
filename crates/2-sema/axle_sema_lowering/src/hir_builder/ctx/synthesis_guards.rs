//! [`SynthesisGuards`] — the re-entry guards of stdlib-class synthesis, and
//! the balanced doors onto them.
//!
//! Pipeline role: `hir_builder::stdlib_class::synthesize` walks a class's
//! `extends` chain and its field types, and both can lead back to a class
//! whose own synthesis is still on the stack. A class reserves its id and
//! registers its name before it lowers anything, so almost every re-entry
//! short-circuits on `lookup_type` and needs no marker. The two that do not
//! are recorded here.
//!
//! Entry invariant: a name is in a set only while the corresponding call is on
//! the stack. That is why the sets are private and reachable only through
//! [`LowerCtx::with_layout_in_progress`] and
//! [`LowerCtx::with_extends_lookup`]: a hand-written `insert` / `remove` pair
//! is balanced by whoever wrote it, and a name left behind by an early return
//! makes every later inheritance from that class report a cycle that is not
//! there.
//!
//! Exit invariant: both sets are empty once the outermost `synthesize`
//! returns.

use std::collections::HashSet;

use super::lower_ctx::LowerCtx;

/// Why a parent class cannot be laid out into its child right now.
///
/// Both verdicts mean the same thing mechanically — the parent's
/// `field_layouts` entry is written on the way out of `materialise`, so it
/// does not exist yet and the lookup would answer with no fields, putting
/// every inherited slot at the wrong offset with nothing red. They differ in
/// *whose* fault it is, which is the whole reason the two sets are kept apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParentBlock {
    /// The parent is on the `extends` path being walked right now: the
    /// hierarchy cycles and the metadata blob is malformed.
    CyclicExtends,
    /// The parent is mid-synthesis for another reason — it named this class
    /// from one of its own fields (`class A { next : B }` with `B extends A`),
    /// so `A` is unfinished when `B` asks for its layout. Not a cycle: the
    /// stdlib source is what has to change.
    LayoutUnfinished,
}

/// The names whose stdlib-class synthesis is currently on the stack.
///
/// Two sets rather than one, because the second is what tells [`ParentBlock`]'s
/// two verdicts apart.
#[derive(Default)]
pub(crate) struct SynthesisGuards {
    /// Classes whose `materialise` is running — the ones whose `field_layouts`
    /// entry does not exist yet. Membership is the refusal.
    layout_in_progress: HashSet<String>,

    /// Classes whose **parent lookup** is running. Held around that single
    /// lookup and nothing else, so a descendant reached later through a field
    /// is not read as a cycle.
    extends_in_progress: HashSet<String>,
}

impl LowerCtx {
    /// Run `f` with `class` marked as having an unfinished layout, then clear
    /// the mark.
    ///
    /// Balanced for the normal return path: `f` returns by value and
    /// production code never panics (CONV-023), so the removal always runs.
    /// This is not a `Drop` guard — a panic inside `f` would leave the mark
    /// behind, which is the same trade the sibling `with_*` helpers on
    /// [`LowerCtx`] make.
    pub(crate) fn with_layout_in_progress<R>(
        &mut self,
        class: &str,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.synthesis_guards
            .layout_in_progress
            .insert(class.to_string());
        let r = f(self);
        self.synthesis_guards.layout_in_progress.remove(class);
        r
    }

    /// Run `f` — the lookup of `class`'s own parent — with `class` marked as
    /// walking its `extends` chain, then clear the mark.
    ///
    /// Balanced on the same terms as [`Self::with_layout_in_progress`]. The
    /// window is deliberately the single parent lookup: widening it to the
    /// whole of `materialise` would make every class reached through a field
    /// look like a cyclic hierarchy.
    pub(crate) fn with_extends_lookup<R>(
        &mut self,
        class: &str,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.synthesis_guards
            .extends_in_progress
            .insert(class.to_string());
        let r = f(self);
        self.synthesis_guards.extends_in_progress.remove(class);
        r
    }

    /// Why `parent` cannot be inherited from right now, or `None` when it can.
    ///
    /// One query rather than two set lookups at the call site: the second set
    /// is only ever meaningful once the first has answered yes, and asking
    /// them in the other order returns a verdict about a class that is not
    /// blocked at all.
    pub(crate) fn parent_layout_block(&self, parent: &str) -> Option<ParentBlock> {
        if !self.synthesis_guards.layout_in_progress.contains(parent) {
            return None;
        }
        let block = match self.synthesis_guards.extends_in_progress.contains(parent) {
            true => ParentBlock::CyclicExtends,
            false => ParentBlock::LayoutUnfinished,
        };
        Some(block)
    }
}
