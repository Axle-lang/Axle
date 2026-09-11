//! Emitting a call: to a known function, through a pointer, and into the top
//! of a block that is not the current one.
//!
//! The operands and the signature they imply are [`CallArgs`](super::CallArgs)'s;
//! what is here is the instruction.

use inkwell::types::FunctionType;
use inkwell::values::{CallSiteValue, FunctionValue, PointerValue};

use super::{Block, CallArgs, FnBuilder, IrResult};

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Emit `call function(args)` named `name`, returning the call site
    /// (callers read its basic value, or ignore it for a void call).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn call(
        &self,
        function: FunctionValue<'ctx>,
        args: &CallArgs<'ctx>,
        name: &str,
    ) -> IrResult<CallSiteValue<'ctx>> {
        Ok(self.builder.build_call(function, args.values(), name)?)
    }

    /// Emit an indirect `call` through a function pointer, given the callee's
    /// LLVM `fn_ty` signature. Used for calling a first-class function value
    /// (a lambda / function reference) whose concrete callee is not known at
    /// build time.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn call_indirect(
        &self,
        fn_ty: FunctionType<'ctx>,
        fn_ptr: PointerValue<'ctx>,
        args: &CallArgs<'ctx>,
        name: &str,
    ) -> IrResult<CallSiteValue<'ctx>> {
        Ok(self
            .builder
            .build_indirect_call(fn_ty, fn_ptr, args.values(), name)?)
    }

    /// Emit a call at the **top of `block`**, wherever the builder currently
    /// sits, and leave the builder where it was.
    ///
    /// For a value that must dominate every use in the function without relying
    /// on a later pass to hoist it: the entry block dominates everything, and a
    /// call placed there is outside every loop by construction. The caller owns
    /// the claim that the callee is safe to run unconditionally — placing it in
    /// the entry block executes it on every path through the function, including
    /// paths that would never have reached the original site.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError) from the call.
    pub fn call_at_top_of(
        &self,
        block: Block<'ctx>,
        function: FunctionValue<'ctx>,
        args: &CallArgs<'ctx>,
        name: &str,
    ) -> IrResult<CallSiteValue<'ctx>> {
        self.with_position_at_top_of(block, |fb| fb.call(function, args, name))
    }
}
