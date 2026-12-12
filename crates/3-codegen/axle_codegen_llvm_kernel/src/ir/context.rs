//! [`Context`] — the arena one compilation's LLVM types, values and modules
//! live in, and [`Builder`], the insertion point that writes into them.
//!
//! Everything else in this crate is borrowed from a `Context`: a
//! [`Repr`](crate::types::Repr) is interned in one, a
//! [`Value`](super::Value) is produced inside one, and two of them can
//! never meet. Holding LLVM's own context handed the holder every door LLVM
//! has, which is the reach this vocabulary exists to close — so what a back
//! end gets is the three things it actually opens: the type family, a module,
//! and a builder.

use inkwell::builder::Builder as LlvmBuilder;
use inkwell::context::Context as LlvmContext;
use inkwell::memory_buffer::MemoryBuffer;

use crate::builder::{FnBuilder, Types};
use crate::module::ir_module::Module;

/// The arena a compilation's LLVM state lives in.
pub struct Context {
    llvm: LlvmContext,
}

impl Context {
    /// A fresh, empty context.
    #[must_use]
    pub fn new() -> Self {
        Self {
            llvm: LlvmContext::create(),
        }
    }

    /// The LLVM types living in it.
    #[must_use]
    pub fn types(&self) -> Types<'_> {
        Types::of(&self.llvm)
    }

    /// A fresh, empty module named `name`.
    #[must_use]
    pub fn open_module(&self, name: &str) -> Module<'_> {
        Module::open(&self.llvm, name)
    }

    /// Parse textual LLVM IR into a fresh module, `label` naming the buffer in
    /// LLVM's own diagnostics.
    ///
    /// The one way in for IR this compilation did not build — a replay, a
    /// hand-written test input. `Err` carries LLVM's parse message verbatim,
    /// because what it says about a line of IR is more than a caller could
    /// reconstruct.
    ///
    /// **The buffer is copied, not borrowed, and that is load-bearing.** An
    /// LLVM IR lexer reads one byte past the last as its end-of-input sentinel,
    /// so the buffer must end in `'\0'`; a bare `&str` hands it no such byte
    /// (the non-owning `create_from_memory_range` requires none), and the lexer
    /// then reads whatever the allocator left there — usually zero, which is
    /// why the bug hides. `create_from_memory_range_copy` allocates an
    /// LLVM-owned buffer, zero-fills the sentinel and copies the text in, so
    /// every caller is sentinel-correct without spelling the dance.
    ///
    /// The buffer is then owned by LLVM through the parse, and parsing interns
    /// names and constants into the context, so the returned module references
    /// neither the copy nor the caller's `text`.
    ///
    /// # Errors
    /// LLVM's message when `text` is not well-formed IR.
    pub fn parse_ir(&self, text: &[u8], label: &str) -> Result<Module<'_>, String> {
        let buffer = MemoryBuffer::create_from_memory_range_copy(text, label);
        self.llvm
            .create_module_from_ir(buffer)
            .map(Module::adopt)
            .map_err(|e| e.to_string())
    }

    /// A builder over this context, with no insertion point yet.
    #[must_use]
    pub fn open_builder(&self) -> Builder<'_> {
        Builder {
            ctx: &self.llvm,
            builder: self.llvm.create_builder(),
        }
    }

    /// The context itself, for the kernel's own use.
    pub(crate) fn llvm(&self) -> &LlvmContext {
        &self.llvm
    }
}

impl Default for Context {
    fn default() -> Self {
        Self::new()
    }
}

/// Where instructions are written.
///
/// Held for as long as a module is being emitted, and handed to a lowerer one
/// burst at a time as a [`FnBuilder`]. The split is the borrow: a [`FnBuilder`]
/// borrows this immutably, so a lowerer acquires one for a run of plumbing and
/// re-acquires it after any step that needs the back end mutably.
pub struct Builder<'ctx> {
    ctx: &'ctx LlvmContext,
    builder: LlvmBuilder<'ctx>,
}

impl<'ctx> Builder<'ctx> {
    /// The IR-assembly carrier over this insertion point.
    #[must_use]
    pub fn ir(&self) -> FnBuilder<'ctx, '_> {
        FnBuilder::new(self.ctx, &self.builder)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Well-formed text with no trailing NUL parses, and the definitions it holds are
    /// the module's: the copy into an LLVM-owned buffer supplies the terminator.
    #[test]
    fn test_parse_ir_returns_the_module_holding_the_parsed_definitions() {
        let ctx = Context::new();

        let module = ctx
            .parse_ir(
                b"define i64 @answer() {\nentry:\n  ret i64 42\n}\n",
                "answer.ll",
            )
            .expect("well-formed IR must parse");

        assert!(
            module.function("answer").is_some(),
            "the parsed definition must be in the returned module"
        );
        assert!(module.verify().is_ok(), "the parsed module must verify");
    }

    /// Text that is not IR is refused with LLVM's message, never an empty module that
    /// would read as a valid program with nothing in it.
    #[test]
    fn test_parse_ir_refuses_malformed_text_with_a_message() {
        let ctx = Context::new();

        let refusal = ctx.parse_ir(b"this is not llvm ir", "bad.ll").err();

        assert!(
            refusal.as_ref().is_some_and(|message| !message.is_empty()),
            "a refused parse must carry LLVM's message, got {refusal:?}"
        );
    }
}
