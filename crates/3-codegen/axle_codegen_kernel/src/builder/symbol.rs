//! What a module defines and the linker resolves: a function and a global.
//!
//! Neither is a [`Value`](crate::ir::Value) — LLVM types both as values, but
//! neither is a thing an expression computes, and a door that accepted one
//! where a result was meant would type-check. They are what a *module* holds,
//! so they are named after that.

use inkwell::values::{BasicValue, FunctionValue, GlobalValue};

use super::sealed::Wraps;
use super::{FnRepr, Pointer, Value};

/// A function this module declares or defines.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Function<'ctx>(FunctionValue<'ctx>);

/// A global this module defines.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Global<'ctx>(GlobalValue<'ctx>);

impl<'ctx> Function<'ctx> {
    /// Parameter `index`, or `None` when the function declares none there.
    ///
    /// Narrow it with [`Value::as_int`](super::Value::as_int) and its
    /// siblings: a parameter's kind is the signature's, which the caller
    /// wrote and this cannot re-state.
    #[must_use]
    pub fn param(self, index: u32) -> Option<super::Value<'ctx>> {
        self.0.get_nth_param(index).map(super::Value::wrap)
    }

    /// How many parameters it declares.
    #[must_use]
    pub fn param_count(self) -> u32 {
        self.0.count_params()
    }

    /// How many blocks its body holds — zero for a declaration.
    ///
    /// The question a test asks to tell a region that emitted its arms from
    /// one that folded them away, and the question an inliner's precondition
    /// asks of a callee.
    #[must_use]
    pub fn block_count(self) -> u32 {
        self.0.count_basic_blocks()
    }

    /// Its blocks, in the order LLVM lists them — which is the order they are
    /// laid out in, not the order they were minted in.
    pub fn blocks(self) -> impl Iterator<Item = super::Block<'ctx>> {
        self.0
            .get_basic_blocks()
            .into_iter()
            .map(super::Block::wrap)
    }

    /// The signature it was declared with.
    #[must_use]
    pub fn repr(self) -> FnRepr<'ctx> {
        FnRepr::wrap(self.0.get_type())
    }

    /// Its address, as a value a call can pass or a store can write.
    ///
    /// A function is not a [`Value`](super::Value) — nothing computes one —
    /// but its address is, and that is what a function pointer, a vtable slot
    /// and a spawn thunk's argument all hold.
    #[must_use]
    pub fn address(self) -> Pointer<'ctx> {
        Pointer::wrap(self.0.as_global_value().as_pointer_value())
    }

    /// The symbol name the linker will see.
    #[must_use]
    pub fn name(self) -> String {
        self.0.get_name().to_string_lossy().into_owned()
    }

    /// This function as LLVM prints it — its declaration, and its body when it
    /// has one.
    ///
    /// The unit an attribute test reads back: an attribute lands on the
    /// function's own line or on one of its parameters, and a module-wide dump
    /// would make a substring match answer about a neighbour.
    #[must_use]
    pub fn text(self) -> String {
        use inkwell::values::AnyValue;
        self.0.print_to_string().to_string()
    }

    /// `true` when nothing in the module refers to it.
    ///
    /// What a post-link sweep asks before deleting a declaration: a symbol
    /// nothing names costs a linker input and a diagnostic if it never
    /// resolves.
    #[must_use]
    pub fn is_unused(self) -> bool {
        self.0
            .as_global_value()
            .as_pointer_value()
            .get_first_use()
            .is_none()
    }
}

impl<'ctx> Global<'ctx> {
    /// Its address — what every load and store of it goes through.
    #[must_use]
    pub fn address(self) -> Pointer<'ctx> {
        Pointer::wrap(self.0.as_pointer_value())
    }

    /// Give it the constant `value` as its contents.
    ///
    /// A global with no initialiser is a *declaration* — storage some other
    /// translation unit defines — so this is what turns one into a definition,
    /// and the reason the get-or-define doors leave it to the caller.
    pub fn set_initializer(self, value: impl Into<Value<'ctx>>) {
        self.0.set_initializer(&value.into().llvm());
    }

    /// Require its storage to start at a multiple of `bytes`.
    ///
    /// Asked where a header the program reads through a pointer has an
    /// alignment the type alone does not state — a string literal whose
    /// length word sits in front of the bytes.
    pub fn set_alignment(self, bytes: u32) {
        self.0.set_alignment(bytes);
    }
}

impl<'ctx> Wraps<'ctx> for Function<'ctx> {
    type Llvm = FunctionValue<'ctx>;

    fn wrap(f: FunctionValue<'ctx>) -> Self {
        Self(f)
    }

    fn llvm(self) -> FunctionValue<'ctx> {
        self.0
    }
}

impl<'ctx> Wraps<'ctx> for Global<'ctx> {
    type Llvm = GlobalValue<'ctx>;

    fn wrap(g: GlobalValue<'ctx>) -> Self {
        Self(g)
    }

    fn llvm(self) -> GlobalValue<'ctx> {
        self.0
    }
}

/// See [`super::value`]'s test adoption.
#[cfg(test)]
mod adopt_for_tests {

    use inkwell::values::{FunctionValue, GlobalValue};

    use super::{Function, Global};

    impl<'ctx> From<FunctionValue<'ctx>> for Function<'ctx> {
        fn from(f: FunctionValue<'ctx>) -> Self {
            Self(f)
        }
    }

    impl<'ctx> From<GlobalValue<'ctx>> for Global<'ctx> {
        fn from(g: GlobalValue<'ctx>) -> Self {
            Self(g)
        }
    }
}
