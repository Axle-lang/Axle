//! [`TagRoutes`] — the `n`-way branch on an integer tag whose targets the caller
//! already holds.
//!
//! [`TagSwitch`](super::TagSwitch) appends one block per tag and joins them. Here
//! many tags share a block that exists for another reason, as every class a
//! `catch` clause accepts leads to its one handler. The routes are asked in the
//! order they are filed: a tag filed twice keeps the first, which a `switch`
//! refuses to say for itself, since two cases of one value do not verify.

use crate::builder::{FnBuilder, Int, IrResult};
use crate::ir::Block;

/// Routes being filed for one tag, with no `switch` emitted yet.
///
/// Dropping one leaves the block it was meant for without a terminator — what the
/// `#[must_use]` is for.
#[must_use = "routes not closed have emitted no `switch`, and their block branches nowhere"]
pub struct TagRoutes<'ctx> {
    tag: Int<'ctx>,
    /// `(tag constant, target)`, each constant once.
    routes: Vec<(Int<'ctx>, Block<'ctx>)>,
}

impl<'ctx> TagRoutes<'ctx> {
    /// No route yet: every value of `tag` goes to the default of [`Self::close`].
    pub fn on(tag: Int<'ctx>) -> Self {
        Self {
            tag,
            routes: Vec::new(),
        }
    }

    /// Send `value` to `target`, unless an earlier route already took it.
    pub fn route_unless_taken(&mut self, value: Int<'ctx>, target: Block<'ctx>) {
        if self.routes.iter().all(|(taken, _)| *taken != value) {
            self.routes.push((value, target));
        }
    }

    /// Emit the `switch` where the builder sits, a tag no route took going to
    /// `otherwise`.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when a route's constant is not
    /// of the tag's width, or the builder's block already ended.
    pub fn close(self, fb: &FnBuilder<'ctx, '_>, otherwise: Block<'ctx>) -> IrResult<()> {
        fb.switch(self.tag, otherwise, &self.routes)?;
        Ok(())
    }
}
