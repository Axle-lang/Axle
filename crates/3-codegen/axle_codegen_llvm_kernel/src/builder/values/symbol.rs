//! What a module defines and the linker resolves: a function and a global.
//!
//! Neither is a [`Value`](crate::ir::Value) — LLVM types both as values, but
//! neither is a thing an expression computes, and a door that accepted one
//! where a result was meant would type-check. They are what a *module* holds,
//! so they are named after that.

use inkwell::values::{AnyValue, AsValueRef, BasicValue, FunctionValue, GlobalValue};

use crate::annotate::attributes::ProvenAlignment;
use crate::builder::sealed::Wraps;
use crate::builder::{FnRepr, Pointer, Value};

/// A function this module declares or defines.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Function<'ctx> {
    llvm: FunctionValue<'ctx>,
}

/// A global this module defines.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Global<'ctx> {
    llvm: GlobalValue<'ctx>,
}

impl<'ctx> Function<'ctx> {
    /// Parameter `index`, or `None` when the function declares none there.
    ///
    /// Narrow it with [`Value::as_int`](crate::builder::Value::as_int) and its
    /// siblings: a parameter's kind is the signature's, which the caller
    /// wrote and this cannot re-state.
    #[must_use]
    pub fn param(self, index: u32) -> Option<crate::builder::Value<'ctx>> {
        self.llvm
            .get_nth_param(index)
            .map(crate::builder::Value::wrap)
    }

    /// How many parameters it declares.
    #[must_use]
    pub fn param_count(self) -> u32 {
        self.llvm.count_params()
    }

    /// How many blocks its body holds — zero for a declaration.
    ///
    /// The question a test asks to tell a region that emitted its arms from
    /// one that folded them away, and the question an inliner's precondition
    /// asks of a callee.
    #[must_use]
    pub fn block_count(self) -> u32 {
        self.llvm.count_basic_blocks()
    }

    /// Its blocks, in the order LLVM lists them — which is the order they are
    /// laid out in, not the order they were minted in.
    pub fn blocks(self) -> impl Iterator<Item = crate::builder::Block<'ctx>> {
        self.llvm
            .get_basic_blocks()
            .into_iter()
            .map(crate::builder::Block::wrap)
    }

    /// The signature it was declared with.
    #[must_use]
    pub fn repr(self) -> FnRepr<'ctx> {
        FnRepr::wrap(self.llvm.get_type())
    }

    /// Its address, as a value a call can pass or a store can write.
    ///
    /// A function is not a [`Value`](crate::builder::Value) — nothing computes one —
    /// but its address is, and that is what a function pointer, a vtable slot
    /// and a spawn thunk's argument all hold.
    #[must_use]
    pub fn address(self) -> Pointer<'ctx> {
        Pointer::wrap(self.llvm.as_global_value().as_pointer_value())
    }

    /// The symbol name the linker will see.
    #[must_use]
    pub fn name(self) -> String {
        self.llvm.get_name().to_string_lossy().into_owned()
    }

    /// This function as LLVM prints it — its declaration, and its body when it
    /// has one.
    ///
    /// The unit an attribute test reads back: an attribute lands on the
    /// function's own line or on one of its parameters, and a module-wide dump
    /// would make a substring match answer about a neighbour.
    #[must_use]
    pub fn text(self) -> String {
        self.llvm.print_to_string().to_string()
    }

    /// `true` when nothing in the module refers to it.
    ///
    /// What a post-link sweep asks before deleting a declaration: a symbol
    /// nothing names costs a linker input and a diagnostic if it never
    /// resolves.
    #[must_use]
    pub fn is_unused(self) -> bool {
        self.llvm
            .as_global_value()
            .as_pointer_value()
            .get_first_use()
            .is_none()
    }

    /// `true` when a personality function is attached. Meaningful only beside
    /// an EH pad — [`Self::has_eh_pad`] — and Axle's polling model emits none.
    #[must_use]
    pub fn has_personality(self) -> bool {
        self.llvm.has_personality_function()
    }

    /// `true` when any block holds an exception-handling pad — an `invoke`, a
    /// `landingpad`, a `catchswitch` / `catchpad` / `cleanuppad` funclet, or the
    /// `catchret` / `cleanupret` / `resume` that leaves one.
    #[must_use]
    pub fn has_eh_pad(self) -> bool {
        self.blocks().any(|block| {
            let mut inst = block.first_instruction();
            while let Some(current) = inst {
                if current.is_eh_pad() {
                    return true;
                }
                inst = current.next();
            }
            false
        })
    }

    /// Detach the personality function, leaving the body bare. Idempotent.
    // The clear has no inkwell door — the read and the write do — so this is
    // the one raw call here, granted on the item the way `ir_module` and
    // `lld` grant theirs rather than widening the crate's `deny(unsafe_code)`.
    #[allow(unsafe_code)]
    pub fn clear_personality(self) {
        use inkwell::llvm_sys::core::LLVMSetPersonalityFn;

        if !self.llvm.has_personality_function() {
            return;
        }
        // SAFETY: `self.llvm` is a live function value owned by this context;
        // the C API reads only the value ref it wraps and the operand it is
        // given (null clears the field), and dereferences no other pointer.
        unsafe {
            LLVMSetPersonalityFn(self.llvm.as_value_ref(), std::ptr::null_mut());
        }
    }
}

impl<'ctx> Global<'ctx> {
    /// Its address — what every load and store of it goes through.
    #[must_use]
    pub fn address(self) -> Pointer<'ctx> {
        Pointer::wrap(self.llvm.as_pointer_value())
    }

    /// Give it the constant `value` as its contents.
    ///
    /// A global with no initialiser is a *declaration* — storage some other
    /// translation unit defines — so this is what turns one into a definition,
    /// and the reason the get-or-define doors leave it to the caller.
    pub fn set_initializer(self, value: impl Into<Value<'ctx>>) {
        self.llvm.set_initializer(&value.into().llvm());
    }

    /// Require its storage to start at a multiple of `proven` bytes.
    ///
    /// Asked where a header the program reads through a pointer has an
    /// alignment the type alone does not state — a string literal whose
    /// length word sits in front of the bytes. The [`ProvenAlignment`] carries
    /// the operand's domain, so a value LLVM has no `align` encoding for never
    /// reaches the global and cannot surface as a late `verify()` abort.
    pub fn set_alignment(self, proven: ProvenAlignment) {
        self.llvm.set_alignment(proven.bytes());
    }
}

impl<'ctx> Wraps<'ctx> for Function<'ctx> {
    type Llvm = FunctionValue<'ctx>;

    fn wrap(f: FunctionValue<'ctx>) -> Self {
        Self { llvm: f }
    }

    fn llvm(self) -> FunctionValue<'ctx> {
        self.llvm
    }
}

impl<'ctx> Wraps<'ctx> for Global<'ctx> {
    type Llvm = GlobalValue<'ctx>;

    fn wrap(g: GlobalValue<'ctx>) -> Self {
        Self { llvm: g }
    }

    fn llvm(self) -> GlobalValue<'ctx> {
        self.llvm
    }
}

/// See [`super::value`]'s test adoption.
#[cfg(test)]
mod adopt_for_tests {

    use inkwell::values::{FunctionValue, GlobalValue};

    use super::{Function, Global};

    impl<'ctx> From<FunctionValue<'ctx>> for Function<'ctx> {
        fn from(f: FunctionValue<'ctx>) -> Self {
            Self { llvm: f }
        }
    }

    impl<'ctx> From<GlobalValue<'ctx>> for Global<'ctx> {
        fn from(g: GlobalValue<'ctx>) -> Self {
            Self { llvm: g }
        }
    }
}
