//! The LLVM resources a codegen run mutates — module, builder, type mapper, the
//! user-function table and the module-scoped caches — separated from
//! [`super::program_codegen::ProgramCodegen`] so the write-once contract of
//! [`ModuleCg::functions`] is a type, not a comment.
//!
//! Entry: [`ModuleCg::new`] starts with an empty, unfrozen function table. Exit:
//! after [`ModuleCg::freeze`] no function is declared, so a `FunctionId.0`
//! already observed by a lowered caller cannot move.

use std::collections::HashMap;

use axle_hir_core::ids::FunctionId;

use axle_codegen_llvm_kernel::annotate::MdBuilder;
use axle_codegen_llvm_kernel::ir::{Addr, Builder, Context, Function, Global};
use axle_codegen_llvm_kernel::module::Module;

use crate::concurrency::{ArrayDropThunks, HandedReleases, LaunchReclaims, SpawnThunks};
use crate::expr::leaves::string_literal::CStringPtr;
use crate::optimization::tbaa::TbaaTree;
use crate::types;

/// The five thread-local globals backing the inlined arena fast path, minted by
/// [`crate::alloc::arena_inline::arena_globals`] on the first
/// `ArenaAlloc` so every site shares them.
///
/// Each field is an [`Addr`], stating the slot's type once: a slot read at the
/// wrong width is silent under opaque pointers.
#[derive(Clone, Copy)]
pub(crate) struct ArenaGlobals<'ctx> {
    /// `@axle_arena_cursor : i64` — bytes used in the active chunk.
    pub cursor: Addr<'ctx>,
    /// `@axle_arena_chunk_base : ptr` — start of the active chunk.
    pub chunk_base: Addr<'ctx>,
    /// `@axle_arena_chunk_end : i64` — `chunk_base + CHUNK_SIZE`.
    pub chunk_end: Addr<'ctx>,
    /// `@axle_arena_chunks_len : i64` — live chunk count, in step with the
    /// runtime's `state.chunks.len()`; read inline by the mark/reset fast paths
    /// so they need no FFI call.
    pub chunks_len: Addr<'ctx>,
    /// `@axle_arena_bigs_len : i64` — live big-allocation count, the
    /// `big_allocs.len()` twin of `chunks_len`.
    pub bigs_len: Addr<'ctx>,
}

/// LLVM resources mutated during emission: the write-once [`Self::functions`],
/// the lazy [`Self::string_globals`] and the always-mutable [`Self::module`] /
/// [`Self::builder`] pair.
pub(crate) struct ModuleCg<'ctx> {
    pub(crate) module: Module<'ctx>,
    pub(crate) builder: Builder<'ctx>,
    pub(crate) type_mapper: types::HirTypeMapper<'ctx>,
    /// The **user-function** table indexed by `FunctionId.0`, written in pass 2
    /// (`functions::declare`) and read in pass 3 (`functions::emit_body`).
    ///
    /// Private so [`Self::declare_function`] is the **only** writer: a
    /// `pub(crate)` field would let a module push past the freeze assert, making
    /// write-once a convention. Reads go through [`Self::function`].
    ///
    /// The freeze protects the *index stability* of `FunctionId`, not the
    /// absence of declarations in pass 3: lazily declared runtime externs and
    /// spawn thunks ([`crate::concurrency::thunk::build_thunk`])
    /// are addressed by symbol name or captured directly, so they shift no
    /// observed `FunctionId.0`.
    functions: Vec<Function<'ctx>>,
    /// Moved to [`FunctionTableWindow::Frozen`] by [`Self::freeze`] between pass 2
    /// and pass 3, mirroring sema's `IdTable::frozen`: a later push would shift
    /// indices callers already lowered observed, silent IR corruption. Enforced
    /// in release builds too.
    function_table: FunctionTableWindow,
    /// String-literal globals indexed by `StringId.0` (dense: sema interns them
    /// monotonically), `None` until
    /// [`crate::expr::leaves::string_literal::lower`] first
    /// materialises the literal. The bodies live on `HirProgram::strings`.
    pub(crate) string_globals: Vec<Option<Global<'ctx>>>,
    /// Created on the first arena allocation. The slow path writes through
    /// their addresses, the inlined fast path loads and stores them, and
    /// `ProgramCodegen::emit_arena_rewind_if_used` hands them to
    /// `axle_arena_reset_to_mark`.
    pub(crate) arena_globals: Option<ArenaGlobals<'ctx>>,
    /// Numbers the synthesised thunk names (`__axle_spawn_thunk_<n>`).
    pub(crate) thunk_counter: u32,
    /// The spawn thunks built so far, so two launches of one shape share one
    /// body ([`SpawnThunks`]).
    pub(crate) spawn_thunks: SpawnThunks<'ctx>,
    /// The functions releasing what a launch handed over, one per argument
    /// shape, shared by the worker thunk and the reclaim ([`HandedReleases`]).
    pub(crate) handed_releases: HandedReleases<'ctx>,
    /// The functions giving a refused launch's arguments back, one per
    /// argument shape ([`LaunchReclaims`]).
    pub(crate) launch_reclaims: LaunchReclaims<'ctx>,
    /// The functions releasing an owned `T[]` coroutine frame slot, one per
    /// distinct release ([`ArrayDropThunks`]).
    pub(crate) array_drop_thunks: ArrayDropThunks<'ctx>,
    /// Numbers the read-only globals of all-constant array literals: each is a
    /// distinct symbol even for equal bytes (`unnamed_addr` licenses the linker
    /// to fold them), and the number keeps two *unequal* runs off one name.
    pub(crate) const_array_counter: u32,
    /// Module-scoped C-string interning: a repeated `println(int)` format string
    /// is one `@cstr.N`, collapsing private globals LLVM's own merging would
    /// reach later, if at all.
    pub(crate) cstring_cache: HashMap<String, CStringPtr<'ctx>>,
    /// TBAA nodes, memoised so identical HIR types share one metadata identity,
    /// which LLVM's TBAA semantics rely on.
    pub(crate) tbaa: TbaaTree<'ctx>,
}

/// Whether [`ModuleCg::declare_function`] may still append.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FunctionTableWindow {
    /// Pass 2 is declaring functions; ids are still being handed out.
    Building,
    /// Pass 3 has begun: every observed `FunctionId` index is final.
    Frozen,
}

impl<'ctx> ModuleCg<'ctx> {
    /// A bundle with an empty, unfrozen function table.
    pub(crate) fn new(
        context: &'ctx Context,
        module: Module<'ctx>,
        builder: Builder<'ctx>,
        type_mapper: types::HirTypeMapper<'ctx>,
    ) -> Self {
        Self {
            module,
            builder,
            type_mapper,
            functions: Vec::new(),
            function_table: FunctionTableWindow::Building,
            string_globals: Vec::new(),
            arena_globals: None,
            thunk_counter: 0,
            spawn_thunks: SpawnThunks::default(),
            handed_releases: HandedReleases::default(),
            launch_reclaims: LaunchReclaims::default(),
            array_drop_thunks: ArrayDropThunks::default(),
            const_array_counter: 0,
            cstring_cache: HashMap::new(),
            tbaa: TbaaTree::new(MdBuilder::new(context)),
        }
    }

    /// The LLVM function registered for `id`, `None` if out of range: the only
    /// read door to [`Self::functions`].
    pub(crate) fn function(&self, id: FunctionId) -> Option<Function<'ctx>> {
        self.functions.get(id.0 as usize).copied()
    }

    /// Append a declared function: the sole writer of [`Self::functions`], and
    /// pass 3 must not call it.
    pub(crate) fn declare_function(&mut self, f: Function<'ctx>) {
        assert!(
            self.function_table == FunctionTableWindow::Building,
            "ModuleCg::declare_function called after freeze \
             (function table is write-once between pass 2 and pass 3)"
        );
        self.functions.push(f);
    }

    /// Lock the function table at the pass 2 / pass 3 boundary; a later
    /// [`Self::declare_function`] panics.
    pub(crate) fn freeze(&mut self) {
        self.function_table = FunctionTableWindow::Frozen;
    }
}
