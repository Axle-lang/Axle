//! The program's half of the arena handoff: the four internal functions that
//! move this program's arena globals in and out of one blob, and the start-up
//! call that hands the runtime their addresses.
//!
//! # Pipeline role
//!
//! The inlined arena fast path accumulates into five `internal` thread-local
//! globals — see [`crate::alloc::arena_inline`]. The runtime cannot
//! name them: nothing links it to a symbol this program defines, and those
//! globals carry internal linkage besides. So the program offers the runtime
//! four operations over an opaque `blob` instead, registered once from the
//! program entry's prologue through `axle_arena_ops_register`, and the runtime
//! runs one of them around every context switch.
//!
//! The runtime holds the blob as a `*mut u8` and reads no field of it, so the
//! layout is checked by nothing but this module: `save` and `load` must agree
//! on the five slots, and a transposition swaps two arena words while the
//! module verifies. So the words are one table, [`blob_words`]: the blob's
//! layout, the save and the load are all read off it.
//!
//! # Entry / exit invariants
//!
//! Entry: the program entry point, before any user statement, with the builder
//! in its entry block. Exit: four `internal` functions emitting the operations,
//! the registration call made, and the builder back in the entry block.
//!
//! Registered only when some function of the final HIR allocates in the arena
//! ([`crate::read::program::needs_arena_ops`]) — the condition that
//! also materialises the globals these operations move.

use axle_common::abi::{program_symbol, symbol};

use axle_codegen_llvm_kernel::calls::{CallArgs, FnParams};
use axle_codegen_llvm_kernel::ir::{Addr, Function, Pointer};
use axle_codegen_llvm_kernel::regions::{SynthFn, SynthFnPlan};
use axle_codegen_llvm_kernel::types::{Packing, StructRepr};
use axle_codegen_llvm_kernel::{calls, downcast};

use crate::alloc::arena_inline;
use crate::error::{msg, CodegenError};
use crate::labels;
use crate::runtime::returned;
use crate::{ArenaGlobals, ProgramCodegen};

/// How many words the blob holds: the five arena globals.
const BLOB_WORDS: usize = 5;

/// One arena word of the blob: the live global it mirrors, and the names of
/// the instructions that move it each way.
struct BlobWord<'ctx> {
    global: Addr<'ctx>,
    labels: WordLabels,
}

/// The instruction names of one word's two moves.
struct WordLabels {
    /// The read of the global, on a save.
    saved: &'static str,
    /// The store into the blob's field, on a save.
    saved_slot: &'static str,
    /// The address of the blob's field, on a load.
    loaded_slot: &'static str,
    /// The read out of the blob's field, on a load.
    loaded: &'static str,
}

/// The blob's words in field order: word `n` is field `n`. The order is the
/// globals' declaration order, which a reader of `--emit=llvm` can check the
/// save and the load against.
fn blob_words<'ctx>(g: &ArenaGlobals<'ctx>) -> [BlobWord<'ctx>; BLOB_WORDS] {
    [
        // Bytes used in the active chunk.
        BlobWord {
            global: g.cursor,
            labels: WordLabels {
                saved: labels::LL_ARENA_OPS_SAVE_CURSOR,
                saved_slot: labels::LL_ARENA_OPS_SAVE_CURSOR_SLOT,
                loaded_slot: labels::LL_ARENA_OPS_LOAD_CURSOR_SLOT,
                loaded: labels::LL_ARENA_OPS_LOAD_CURSOR,
            },
        },
        // Start of the active chunk.
        BlobWord {
            global: g.chunk_base,
            labels: WordLabels {
                saved: labels::LL_ARENA_OPS_SAVE_CHUNK_BASE,
                saved_slot: labels::LL_ARENA_OPS_SAVE_CHUNK_BASE_SLOT,
                loaded_slot: labels::LL_ARENA_OPS_LOAD_CHUNK_BASE_SLOT,
                loaded: labels::LL_ARENA_OPS_LOAD_CHUNK_BASE,
            },
        },
        // The active chunk's offset cap.
        BlobWord {
            global: g.chunk_end,
            labels: WordLabels {
                saved: labels::LL_ARENA_OPS_SAVE_CHUNK_END,
                saved_slot: labels::LL_ARENA_OPS_SAVE_CHUNK_END_SLOT,
                loaded_slot: labels::LL_ARENA_OPS_LOAD_CHUNK_END_SLOT,
                loaded: labels::LL_ARENA_OPS_LOAD_CHUNK_END,
            },
        },
        // Live chunk count.
        BlobWord {
            global: g.chunks_len,
            labels: WordLabels {
                saved: labels::LL_ARENA_OPS_SAVE_CHUNKS_LEN,
                saved_slot: labels::LL_ARENA_OPS_SAVE_CHUNKS_LEN_SLOT,
                loaded_slot: labels::LL_ARENA_OPS_LOAD_CHUNKS_LEN_SLOT,
                loaded: labels::LL_ARENA_OPS_LOAD_CHUNKS_LEN,
            },
        },
        // Live big-allocation count.
        BlobWord {
            global: g.bigs_len,
            labels: WordLabels {
                saved: labels::LL_ARENA_OPS_SAVE_BIGS_LEN,
                saved_slot: labels::LL_ARENA_OPS_SAVE_BIGS_LEN_SLOT,
                loaded_slot: labels::LL_ARENA_OPS_LOAD_BIGS_LEN_SLOT,
                loaded: labels::LL_ARENA_OPS_LOAD_BIGS_LEN,
            },
        },
    ]
}

/// The layout of one blob: what each word's global holds, in table order.
///
/// The allocation size is read off this type
/// ([`ProgramCodegen::struct_alloc_size_i64`]), so a sixth word cannot be added
/// to the table and left out of the allocation.
fn blob_type<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    words: &[BlobWord<'ctx>; BLOB_WORDS],
) -> StructRepr<'ctx> {
    let fields = words.each_ref().map(|word| word.global.holds());
    cg.types().struct_of(&fields, Packing::Padded)
}

/// Hand the runtime the four operations, emitting them first.
///
/// The call comes after the definitions because it passes their addresses: a
/// table built from forward declarations would be a table of declarations, and
/// the runtime calls through it.
pub(crate) fn emit_registration(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    let globals = arena_inline::arena_globals(cg)?;
    let words = blob_words(&globals);
    let blob_ty = blob_type(cg, &words);
    // Under a state of their own: the entry function's arena cursor slot and
    // caches name values of that function, not of the four being defined.
    let (blob_new, save, load, release) = cg.emit_under_fresh_state(|cg| {
        Ok((
            build_blob_new(cg, blob_ty)?,
            build_save(cg, blob_ty, &words)?,
            build_load(cg, blob_ty, &words)?,
            build_blob_release(cg, blob_ty)?,
        ))
    })?;

    let register = cg.declare_runtime(symbol::ARENA_OPS_REGISTER)?;
    cg.ir().call(
        register,
        &CallArgs::new()
            .and(blob_new.address())
            .and(save.address())
            .and(load.address())
            .and(release.address()),
        labels::LL_ARENA_OPS_REGISTER_CALL,
    )?;
    Ok(())
}

/// `ptr __axle_program_arena_ops_blob_new()` — reserve one zeroed blob.
///
/// Through the runtime's own blob allocator rather than the module's `malloc`:
/// a blob is a per-context cache that lives as long as its context, which the
/// main thread's frame never ends before the `--alloc-stats` tally is written,
/// so a counted allocation would read as a leak. The runtime aborts with a
/// diagnostic instead of answering null. Zeroed because a fresh blob must
/// describe an *empty* arena, not the previous occupant's chunk table.
fn build_blob_new<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    blob_ty: StructRepr<'ctx>,
) -> Result<Function<'ctx>, CodegenError> {
    let ptr_ty = cg.pointer_type();
    let synth = SynthFn::open(
        &cg.ir(),
        &cg.mcg.module,
        SynthFnPlan {
            name: program_symbol::ARENA_OPS_BLOB_NEW,
            signature: FnParams::new().fn_type(ptr_ty),
            entry: labels::LL_ENTRY_BB,
        },
    )?;

    let size = cg.struct_alloc_size_i64(blob_ty)?;
    let alloc_fn = cg.declare_runtime(symbol::ARENA_BLOB_ALLOC)?;
    let site = cg.ir().call(
        alloc_fn,
        &CallArgs::new().and(size),
        labels::LL_ARENA_OPS_BLOB_ALLOC,
    )?;
    let blob: Pointer = returned::of_call(site, symbol::ARENA_BLOB_ALLOC)?;
    cg.ir().store(blob, blob_ty.const_zero())?;
    cg.ir().ret(Some(blob.into()))?;

    Ok(synth.close(&cg.ir()))
}

/// `void __axle_program_arena_ops_save(ptr blob)` — move the live arena globals
/// into `blob`.
///
/// Runs on the context being left, immediately before it yields.
fn build_save<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    blob_ty: StructRepr<'ctx>,
    words: &[BlobWord<'ctx>; BLOB_WORDS],
) -> Result<Function<'ctx>, CodegenError> {
    let (synth, blob) = open_blob_operation(cg, program_symbol::ARENA_OPS_SAVE)?;

    for (word, field) in words.iter().zip(0u32..) {
        let value = cg.ir().load_at(word.global, word.labels.saved)?;
        cg.ir()
            .store_field(blob_ty, blob, field, value, word.labels.saved_slot)?;
    }

    cg.ir().ret(None)?;
    Ok(synth.close(&cg.ir()))
}

/// `void __axle_program_arena_ops_load(ptr blob)` — move `blob`'s words back
/// into the live arena globals.
///
/// The inverse of [`build_save`].
fn build_load<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    blob_ty: StructRepr<'ctx>,
    words: &[BlobWord<'ctx>; BLOB_WORDS],
) -> Result<Function<'ctx>, CodegenError> {
    let (synth, blob) = open_blob_operation(cg, program_symbol::ARENA_OPS_LOAD)?;

    for (word, field) in words.iter().zip(0u32..) {
        let slot = cg
            .ir()
            .struct_gep(blob_ty, blob, field, word.labels.loaded_slot)?;
        let value = cg.ir().load_at(slot, word.labels.loaded)?;
        cg.ir().store_at(word.global, value)?;
    }

    cg.ir().ret(None)?;
    Ok(synth.close(&cg.ir()))
}

/// `void __axle_program_arena_ops_blob_release(ptr blob)` — hand one blob back.
///
/// Pairs with [`build_blob_new`]'s allocation, with the same size; the runtime
/// runs it once, when the context owning the blob is dropped — never while that
/// context is live.
fn build_blob_release<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    blob_ty: StructRepr<'ctx>,
) -> Result<Function<'ctx>, CodegenError> {
    let (synth, blob) = open_blob_operation(cg, program_symbol::ARENA_OPS_BLOB_RELEASE)?;

    let size = cg.struct_alloc_size_i64(blob_ty)?;
    let free_fn = cg.declare_runtime(symbol::ARENA_BLOB_FREE)?;
    cg.ir().call(
        free_fn,
        &CallArgs::new().and(blob).and(size),
        labels::LL_ARENA_OPS_BLOB_FREE,
    )?;
    cg.ir().ret(None)?;

    Ok(synth.close(&cg.ir()))
}

/// Opens one of the three `void (ptr blob)` operations and answers its `blob`
/// parameter; the caller emits the body and closes the [`SynthFn`].
fn open_blob_operation<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    name: &str,
) -> Result<(SynthFn<'ctx>, Pointer<'ctx>), CodegenError> {
    let ptr_ty = cg.pointer_type();
    let synth = SynthFn::open(
        &cg.ir(),
        &cg.mcg.module,
        SynthFnPlan {
            name,
            signature: FnParams::new().and(ptr_ty).fn_type_void(cg.types()),
            entry: labels::LL_ENTRY_BB,
        },
    )?;
    let blob = blob_parameter(synth.function())?;
    Ok((synth, blob))
}

/// The `blob` parameter of one of the four operations, as a pointer.
fn blob_parameter(f: Function) -> Result<Pointer, CodegenError> {
    Ok(downcast::expect_ptr(
        calls::nth_param(f, 0)?,
        msg::ARENA_OPS_BLOB_PARAM_NOT_PTR,
    )?)
}

#[cfg(test)]
mod tests {
    use axle_common::abi::{program_symbol, symbol};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::HirProgram;
    use axle_hir::stmt::{HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::compile_hir_to_module;
    use crate::test_support::{fn_from_stmts, function_body};

    /// The number of operations the runtime is handed: new, save, load and release.
    const OPERATION_COUNT: usize = 4;

    /// `fn main() : i32 { return 0; }`, with `uses_arena` as the program-level fact
    /// that makes the entry register the operations.
    fn program_ir(uses_arena: bool) -> String {
        let mut hir = HirProgram::new();
        let zero = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let main = fn_from_stmts(
            "main",
            HirType::I32,
            vec![HirStmt::new(HirStmtKind::Return(Some(zero)), Span::dummy())],
        );
        hir.push_function(main);
        hir.uses_arena = uses_arena;

        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("the program compiles");
        module.verify().expect("the program verifies");
        module.ir_text()
    }

    /// An arena program passes all four operations to the runtime in its entry, before
    /// any user statement can switch contexts.
    #[test]
    fn test_arena_ops_registration_passes_all_four_operations_to_the_runtime() {
        let ir = program_ir(true);
        let main = function_body(&ir, "main");
        assert!(
            main.contains(&format!("@{}(", symbol::ARENA_OPS_REGISTER)),
            "the entry must register the operations; main was:\n{main}"
        );
        let operands = main
            .matches(&format!("@{}", program_symbol::ARENA_OPS_PREFIX))
            .count();
        assert_eq!(
            operands, OPERATION_COUNT,
            "the registration must hand over all four operations; main was:\n{main}"
        );
    }

    /// A program with no arena use leaves the runtime alone, so no operation is
    /// emitted for it.
    #[test]
    fn test_arena_ops_registration_is_absent_without_arena_use() {
        let ir = program_ir(false);
        assert!(
            !ir.contains(&format!("@{}(", symbol::ARENA_OPS_REGISTER)),
            "a program without arena use must not register:\n{ir}"
        );
        assert!(
            !ir.contains(&format!("@{}(", program_symbol::ARENA_OPS_SAVE)),
            "a program without arena use must not define the save operation:\n{ir}"
        );
    }

    /// The blob's words are the five arena globals in declaration order, the chunk base
    /// second, so a reordered field would swap two words in the blob.
    #[test]
    fn test_arena_ops_blob_layout_is_the_five_globals_in_declaration_order() {
        let ir = program_ir(true);
        let save = function_body(&ir, program_symbol::ARENA_OPS_SAVE);
        assert!(
            save.contains("{ i64, ptr, i64, i64, i64 }"),
            "the blob must be cursor, chunk base, chunk end, chunk count, big count; save was:\n{save}"
        );
    }

    /// The save writes the four integer words and the chunk base pointer, five in all.
    #[test]
    fn test_arena_ops_save_writes_each_of_the_five_words() {
        let ir = program_ir(true);
        let save = function_body(&ir, program_symbol::ARENA_OPS_SAVE);
        assert_eq!(
            save.lines()
                .filter(|line| line.contains("store i64"))
                .count(),
            4,
            "the cursor, chunk end and both counts are integer words; save was:\n{save}"
        );
        assert_eq!(
            save.lines()
                .filter(|line| line.contains("store ptr"))
                .count(),
            1,
            "the chunk base is the one pointer word; save was:\n{save}"
        );
    }

    /// The load restores the same five words the save wrote, into the live globals.
    #[test]
    fn test_arena_ops_load_restores_each_of_the_five_words() {
        let ir = program_ir(true);
        let load = function_body(&ir, program_symbol::ARENA_OPS_LOAD);
        assert_eq!(
            load.lines()
                .filter(|line| line.contains("store i64"))
                .count(),
            4,
            "the four integer words go back into their globals; load was:\n{load}"
        );
        assert_eq!(
            load.lines()
                .filter(|line| line.contains("store ptr"))
                .count(),
            1,
            "the chunk base goes back into its global; load was:\n{load}"
        );
    }

    /// A fresh blob describes an empty arena, so it is zero-initialised rather than
    /// handed the previous occupant's chunk table.
    #[test]
    fn test_arena_ops_blob_new_zero_initialises_the_blob() {
        let ir = program_ir(true);
        let blob_new = function_body(&ir, program_symbol::ARENA_OPS_BLOB_NEW);
        assert!(
            blob_new.contains("zeroinitializer"),
            "a new blob must be zeroed; blob_new was:\n{blob_new}"
        );
    }

    /// The release hands the blob back through the arena-blob door, which pairs
    /// with the allocation the counting build tallies, and never to the plain
    /// libc `free`.
    #[test]
    fn test_arena_ops_blob_release_frees_the_blob() {
        let ir = program_ir(true);
        let release = function_body(&ir, program_symbol::ARENA_OPS_BLOB_RELEASE);
        assert!(
            release.contains(&format!("@{}(", symbol::ARENA_BLOB_FREE)),
            "the release must free the blob through its own door; release was:\n{release}"
        );
        assert!(
            !release.contains(&format!("@{}(", symbol::FREE)),
            "the release must not hand the blob to the plain `free`; release was:\n{release}"
        );
    }
}
