//! [`SynthFn`] — a helper function the compiler invents, emitted in the middle
//! of lowering something else.
//!
//! A spawn thunk, a function-value adapter, a join-resume state machine: none
//! of them exists in the source, each is built while a lowering is part-way
//! through a caller's body, and each is finished before that body resumes.
//!
//! # The two properties, and what losing either costs
//!
//! **The caller's insertion point comes back.** `open` remembers the block the
//! builder was in and `close` returns to it. Forgotten, the caller's next
//! instruction lands in the helper's body — the lowering continues, LLVM
//! verifies the module, and the emitted program computes something else. There
//! is nothing red anywhere, which is why `close` consumes the region and the
//! type is `#[must_use]`: dropping one instead is a compile error.
//!
//! **The helper is never externally visible.** It carries `Internal` linkage,
//! decided here rather than at each site, because the failure is not local: an
//! `External` helper survives `globaldce`, is interposable, and collides with
//! the same-named helper of another module.
//!
//! # Entry / exit
//!
//! Entry: a positioned builder, anywhere in the caller's body. Exit: the
//! builder back where it was, and the helper's `FunctionValue` in hand.
//!
//! The helper's body is the caller's to emit and to terminate — this region
//! opens the entry block and nothing else, because what a synthesised function
//! computes is exactly the part the kernel cannot know.

use crate::builder::{FnBuilder, IrResult};
use inkwell::basic_block::BasicBlock;
use inkwell::module::{Linkage, Module};
use inkwell::types::FunctionType;
use inkwell::values::FunctionValue;

/// What a synthesised function is: its symbol, its signature, and the label of
/// the entry block the region opens.
///
/// A named group rather than three positionals of which two are strings —
/// nothing at a call site would catch `name` and `entry` transposed, and both
/// would still produce a module that verifies.
pub struct SynthFnPlan<'a, 'ctx> {
    /// The symbol. Minting it — a counter, a mangling — is the caller's.
    pub name: &'a str,
    /// The LLVM signature.
    pub signature: FunctionType<'ctx>,
    /// Label for the entry block.
    pub entry: &'a str,
}

/// An open synthesised function: it exists, its entry block exists, and the
/// builder is inside it.
#[must_use = "an open synthesised function leaves the builder inside it; \
              `close` puts the caller's insertion point back"]
pub struct SynthFn<'ctx> {
    function: FunctionValue<'ctx>,
    /// Where the caller was. `None` when the builder sat in no block, which is
    /// a caller emitting at module scope and has nothing to return to.
    caller_block: Option<BasicBlock<'ctx>>,
}

impl<'ctx> SynthFn<'ctx> {
    /// Declare the helper with `Internal` linkage, open its entry block, and
    /// position the builder there — remembering where the caller was.
    ///
    /// # Errors
    /// Propagates an inkwell builder error.
    pub fn open(
        fb: &FnBuilder<'ctx, '_>,
        module: &Module<'ctx>,
        plan: SynthFnPlan<'_, 'ctx>,
    ) -> IrResult<Self> {
        let caller_block = fb.insert_block();
        let function = module.add_function(plan.name, plan.signature, Some(Linkage::Internal));
        let entry = fb.append_in(function, plan.entry);
        fb.position(entry);
        Ok(Self {
            function,
            caller_block,
        })
    }

    /// The helper, for a body that needs to append further blocks to it or
    /// read its parameters.
    pub fn function(&self) -> FunctionValue<'ctx> {
        self.function
    }

    /// Put the caller's insertion point back and answer the helper.
    ///
    /// Nothing is asserted about the body: an unterminated block is what
    /// `verify()` is for, and this region has no view on what the helper was
    /// supposed to compute.
    pub fn close(self, fb: &FnBuilder<'ctx, '_>) -> FunctionValue<'ctx> {
        if let Some(block) = self.caller_block {
            fb.position(block);
        }
        self.function
    }
}
