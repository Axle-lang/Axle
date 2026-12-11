//! Unit tests of the `arena_alloc` module.

use axle_common::abi::symbol;
use axle_common::{abi, limits, IntBits};
use axle_diagnostics::Span;
use axle_hir_core::ids::{ArenaId, HirNodeId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirAllocStrategy;

use axle_hir::expr::{HirArenaAllocation, HirExpr, HirExprKind};
use axle_hir::program::{HirField, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::annotate::ProvenAlignment;
use axle_codegen_llvm_kernel::calls::FnParams;
use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_llvm_kernel::widths::SignFill;

use super::emit_arena_alloc;
use crate::labels;
use crate::test_support::{block_text, defining_line, fn_from_stmts, function_body, position_of};
use crate::{compile_hir_to_module, CodegenOptions, ProgramCodegen};

/// Name of the function the allocation sites are emitted into.
const HOST: &str = "arena_host";
/// Byte size of the fixture object.
const OBJECT_BYTES: u64 = 24;
/// ABI alignment of the fixture object: a power of two the chunk base guarantees.
const OBJECT_ALIGN: u32 = 8;
/// A request wider than the flagged bump can bound: a standalone block served
/// by the runtime, as a multi-gigabyte array would be.
const WIDE_REQUEST_BYTES: u64 = 1 << 33;
/// An alignment the chunk base cannot guarantee, so the bump must clamp it.
const OVER_ALIGNED: u32 = 64;
/// What the chunk base guarantees, as the signed constant the bump arithmetic
/// prints.
const CHUNK_ALIGN: i64 = limits::ARENA_ALIGN as i64;
/// Byte size and alignment of the one-`i64` struct the HIR-driven test allocates.
const WIDE_BYTES: i64 = 8;

/// How many lines of `body` allocate a slot whose name holds `slot`.
fn allocas_named(body: &str, slot: &str) -> usize {
    body.lines()
        .filter(|line| line.contains("= alloca") && line.contains(&format!("%{slot}")))
        .count()
}

/// The module IR of `sites` arena allocations of `size_bytes` bytes aligned to
/// `align`, emitted back to back into one function named [`HOST`].
fn host_ir(size_bytes: u64, align: u32, sites: usize) -> String {
    let align = ProvenAlignment::claim(align).expect("a fixture alignment is a power of two");
    let context = Context::new();
    let hir = HirProgram::new();
    let mut cg = ProgramCodegen::new_with_opts(
        &context,
        "arena_alloc_test",
        StdlibMetadata::empty(),
        &hir,
        CodegenOptions::default(),
    )
    .expect("ProgramCodegen::new_with_opts must succeed for an empty HIR program");
    let host_ty = FnParams::new().fn_type_void(context.types());
    let host = cg.mcg.module.declare_function(HOST, host_ty, None);
    let entry = cg.ir().append_in(host, labels::LL_ENTRY_BB);
    cg.ir().position(entry);
    let size = cg
        .types()
        .int(IntBits::B64)
        .const_bits(size_bytes, SignFill::Zeroed);
    for _ in 0..sites {
        let _pointer = emit_arena_alloc(&mut cg, size, align).expect("an arena allocation emits");
    }
    cg.ir().ret(None).expect("the host function returns");
    cg.mcg.module.verify().expect("the emitted IR verifies");
    cg.mcg.module.ir_text()
}

fn host_body(size_bytes: u64, align: u32, sites: usize) -> String {
    function_body(&host_ir(size_bytes, align, sites), HOST)
}

/// The IR of `fn probe() { <one arena allocation of a one-i64 struct> }`.
fn wide_object_body() -> String {
    let mut hir = HirProgram::new();
    let wide = hir.push_type(HirTypeDef::Struct {
        name: "Wide".into(),
        fields: vec![HirField {
            name: "x".into(),
            ty: HirType::I64,
            span: Span::dummy(),
            visibility: Visibility::Public,
        }],
        implements: vec![],
        methods: vec![],
        span: Span::dummy(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
    });
    let arena = ArenaId::new(0);
    let allocation = HirExpr::new(
        HirNodeId::new(1),
        Span::dummy(),
        HirType::ArenaRef(Box::new(HirType::User(wide)), arena),
        HirExprKind::ArenaAlloc(HirArenaAllocation {
            ty: wide,
            arena,
            args: vec![],
            strategy: HirAllocStrategy::ArenaBump,
            unwind: Default::default(),
            finalizer: None,
            ctor_fid: None,
            ctor: Default::default(),
        }),
    );
    let mut probe = fn_from_stmts(
        "probe",
        HirType::Unit,
        vec![HirStmt::new(
            HirStmtKind::Expression(allocation),
            Span::dummy(),
        )],
    );
    probe.uses_arena = true;
    hir.push_function(probe);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("the arena probe compiles");
    module.verify().expect("the arena probe verifies");
    function_body(&module.ir_text(), "probe")
}

/// The cursor is rounded up by `align - 1` before the mask, so an already
/// aligned cursor stays put and any other moves to the next boundary.
#[test]
fn test_emit_arena_alloc_rounds_the_cursor_up_by_alignment_minus_one() {
    let body = host_body(OBJECT_BYTES, OBJECT_ALIGN, 1);
    let bump = defining_line(&body, labels::LL_ARENA_CUR_BUMPED);
    assert!(
        bump.contains("add nuw nsw i64")
            && bump.ends_with(&format!(", {}", i64::from(OBJECT_ALIGN) - 1)),
        "the cursor is bumped by align-1 without wrapping — line: {bump}"
    );
}

/// The round-up is completed by masking with the negated alignment.
#[test]
fn test_emit_arena_alloc_masks_the_bumped_cursor_with_the_negated_alignment() {
    let body = host_body(OBJECT_BYTES, OBJECT_ALIGN, 1);
    let aligned = defining_line(&body, labels::LL_ARENA_ALIGNED);
    assert!(
        aligned.contains(&format!("and i64 %{}", labels::LL_ARENA_CUR_BUMPED))
            && aligned.ends_with(&format!(", {}", -i64::from(OBJECT_ALIGN))),
        "the bumped cursor is masked down to the boundary — line: {aligned}"
    );
}

/// The new cursor is the aligned offset plus the object's size, bounded by
/// the chunk so it cannot wrap.
#[test]
fn test_emit_arena_alloc_advances_the_aligned_offset_by_the_object_size() {
    let body = host_body(OBJECT_BYTES, OBJECT_ALIGN, 1);
    let new_cur = defining_line(&body, labels::LL_ARENA_NEW_CUR);
    assert!(
        new_cur.contains(&format!("add nuw nsw i64 %{}", labels::LL_ARENA_ALIGNED))
            && new_cur.ends_with(&format!(", {OBJECT_BYTES}")),
        "the cursor moves past the object — line: {new_cur}"
    );
}

/// The chunk base guarantees only `ARENA_ALIGN`; asking for more would hand
/// out a pointer the base cannot make aligned, so the request is clamped.
#[test]
fn test_emit_arena_alloc_clamps_an_over_aligned_request_to_the_chunk_guarantee() {
    let body = host_body(OBJECT_BYTES, OVER_ALIGNED, 1);
    let bump = defining_line(&body, labels::LL_ARENA_CUR_BUMPED);
    assert!(
        bump.ends_with(&format!(", {}", CHUNK_ALIGN - 1)),
        "the round-up uses the clamped alignment — line: {bump}"
    );
    let aligned = defining_line(&body, labels::LL_ARENA_ALIGNED);
    assert!(
        aligned.ends_with(&format!(", {}", -CHUNK_ALIGN)),
        "the mask uses the clamped alignment — line: {aligned}"
    );
}

/// A one-byte alignment, what a layout reports for a type with nothing to
/// claim, rounds the cursor up by nothing.
#[test]
fn test_emit_arena_alloc_one_byte_alignment_rounds_up_by_nothing() {
    let body = host_body(OBJECT_BYTES, 1, 1);
    let bump = defining_line(&body, labels::LL_ARENA_CUR_BUMPED);
    assert!(
        bump.ends_with(", 0"),
        "an alignment of one rounds up by nothing — line: {bump}"
    );
}

/// The fit test is unsigned against the chunk's cap: both sides are offsets
/// the arithmetic keeps below `CHUNK_SIZE`.
#[test]
fn test_emit_arena_alloc_fit_test_is_unsigned_against_the_chunk_end() {
    let body = host_body(OBJECT_BYTES, OBJECT_ALIGN, 1);
    let fits = defining_line(&body, labels::LL_ARENA_FITS);
    assert!(
        fits.contains(&format!("icmp ule i64 %{}", labels::LL_ARENA_NEW_CUR)),
        "the new cursor is compared unsigned-less-or-equal to the end — line: {fits}"
    );
}

/// A request too wide for the flagged sums is compared against the room left
/// in the chunk, and its sum carries no no-wrap flag a huge size could break.
#[test]
fn test_emit_arena_alloc_wide_request_compares_size_against_the_room_left() {
    let body = host_body(WIDE_REQUEST_BYTES, OBJECT_ALIGN, 1);
    let room = defining_line(&body, labels::LL_ARENA_ROOM);
    assert!(
        room.contains(&format!("sub i64 %{}", labels::LL_ARENA_END_LOAD))
            && room.ends_with(&format!(", %{}", labels::LL_ARENA_ALIGNED)),
        "the room is the chunk end less the aligned offset — line: {room}"
    );
    let fits = defining_line(&body, labels::LL_ARENA_FITS);
    assert!(
        fits.contains("icmp ule i64") && fits.ends_with(&format!(", %{}", labels::LL_ARENA_ROOM)),
        "the size is compared unsigned against the room — line: {fits}"
    );
    let new_cur = defining_line(&body, labels::LL_ARENA_NEW_CUR);
    assert!(
        !new_cur.contains("nuw") && !new_cur.contains("nsw"),
        "a sum that may wrap carries no no-wrap flag — line: {new_cur}"
    );
}

/// The exhaustion branch carries the profile that keeps the in-chunk path hot.
#[test]
fn test_emit_arena_alloc_fit_branch_carries_a_branch_profile() {
    let body = host_body(OBJECT_BYTES, OBJECT_ALIGN, 1);
    let branch = body
        .lines()
        .map(str::trim_start)
        .find(|line| line.starts_with(&format!("br i1 %{}", labels::LL_ARENA_FITS)))
        .unwrap_or_else(|| panic!("the fit test is a branch — body:\n{body}"));
    assert!(
        branch.contains("!prof"),
        "the branch states which side is hot — line: {branch}"
    );
}

/// The hot path commits the cursor to the promotable slot, indexes the chunk
/// base, asserts the base non-null, and never calls the runtime.
#[test]
fn test_emit_arena_alloc_fast_path_commits_the_cursor_and_never_calls_the_runtime() {
    let body = host_body(OBJECT_BYTES, OBJECT_ALIGN, 1);
    let fast = block_text(&body, labels::LL_ARENA_FAST_BB);
    assert!(
        fast.contains(&format!(
            "store i64 %{}, ptr %{}",
            labels::LL_ARENA_NEW_CUR,
            labels::LL_ARENA_CURSOR_SLOT
        )),
        "the new cursor is stored to the hot slot — fast block:\n{fast}"
    );
    assert!(
        fast.contains(&format!(
            "@llvm.assume(i1 %{})",
            labels::LL_ARENA_BASE_NONNULL
        )),
        "the base is assumed non-null on the hit path — fast block:\n{fast}"
    );
    let pointer = fast
        .lines()
        .find(|line| line.contains("getelementptr inbounds"))
        .unwrap_or_else(|| panic!("the pointer is a byte step — fast block:\n{fast}"));
    assert!(
        pointer.contains(&format!("i64 %{}", labels::LL_ARENA_ALIGNED)),
        "the pointer is the base plus the aligned offset — line: {pointer}"
    );
    assert!(
        !fast.contains(symbol::ARENA_ALLOC_SLOW),
        "the hit path never crosses the FFI boundary — fast block:\n{fast}"
    );
}

/// The runtime writes a cold scratch cursor, not the hot slot, and is handed
/// the four globals it refills; the pointer it returns claims the chunk
/// alignment and the object's size.
#[test]
fn test_emit_arena_alloc_slow_call_passes_scratch_cursor_and_chunk_globals() {
    let body = host_body(OBJECT_BYTES, OBJECT_ALIGN, 1);
    let slow = block_text(&body, labels::LL_ARENA_SLOW_BB);
    let callee = format!("@{}(", symbol::ARENA_ALLOC_SLOW);
    let call = slow
        .lines()
        .find(|line| line.contains(&callee))
        .unwrap_or_else(|| panic!("the slow block calls the runtime — slow block:\n{slow}"));
    assert!(
        call.contains(&format!(
            "(i64 {OBJECT_BYTES}, ptr %{}",
            labels::LL_ARENA_SLOW_CUR
        )),
        "the runtime gets the size and the scratch cursor — line: {call}"
    );
    assert!(
        !call.contains(&format!("%{}", labels::LL_ARENA_CURSOR_SLOT)),
        "the hot slot's address must not escape — line: {call}"
    );
    let globals = [
        symbol::ARENA_CHUNK_BASE,
        symbol::ARENA_CHUNK_END,
        symbol::ARENA_CHUNKS_LEN,
        symbol::ARENA_BIGS_LEN,
    ]
    .map(|name| position_of(call, &format!("@{name}")));
    assert!(
        globals.windows(2).all(|pair| pair[0] < pair[1]),
        "the globals follow the runtime's parameter order — line: {call}"
    );
    assert!(
        call.contains(&format!("align {}", limits::ARENA_ALIGN))
            && call.contains(&format!("dereferenceable_or_null({OBJECT_BYTES})")),
        "the result claims the chunk alignment and the object size — line: {call}"
    );
}

/// Two of the runtime's returns leave the cursor out-parameter unwritten, so
/// the scratch starts as the live cursor.
#[test]
fn test_emit_arena_alloc_slow_path_seeds_the_scratch_with_the_live_cursor() {
    let body = host_body(OBJECT_BYTES, OBJECT_ALIGN, 1);
    let slow = block_text(&body, labels::LL_ARENA_SLOW_BB);
    let load_at = position_of(
        &slow,
        &format!("load i64, ptr %{}", labels::LL_ARENA_CURSOR_SLOT),
    );
    let seed_at = position_of(&slow, &format!("store i64 %{}", labels::LL_ARENA_CUR_LOAD));
    let call_at = position_of(&slow, symbol::ARENA_ALLOC_SLOW);
    assert!(
        load_at < seed_at && seed_at < call_at,
        "the scratch is seeded before the runtime may read it — slow block:\n{slow}"
    );
    let seed = slow[seed_at..].lines().next().unwrap_or_default();
    assert!(
        seed.contains(&format!("ptr %{}", labels::LL_ARENA_SLOW_CUR)),
        "the seed lands in the scratch — line: {seed}"
    );
}

/// After the runtime swapped a chunk, the hot cursor takes the scratch value
/// and the cached base and cap are reloaded from the globals.
#[test]
fn test_emit_arena_alloc_slow_path_refreshes_the_hot_slots_after_the_runtime_call() {
    let body = host_body(OBJECT_BYTES, OBJECT_ALIGN, 1);
    let resumed = block_text(&body, labels::LL_ARENA_SLOW_NULL_OK);
    let stores_to = |slot: &str| {
        resumed
            .lines()
            .any(|line| line.contains("store ") && line.contains(&format!("ptr %{slot}")))
    };
    assert!(
        stores_to(labels::LL_ARENA_CURSOR_SLOT),
        "the scratch cursor is copied into the hot slot — block:\n{resumed}"
    );
    assert!(
        stores_to(labels::LL_ARENA_BASE_SLOT),
        "the cached chunk base is refreshed — block:\n{resumed}"
    );
    assert!(
        stores_to(labels::LL_ARENA_END_SLOT),
        "the cached chunk cap is refreshed — block:\n{resumed}"
    );
}

/// A refused chunk aborts with the arena's own message instead of handing the
/// constructor address zero.
#[test]
fn test_emit_arena_alloc_refused_chunk_aborts_with_the_out_of_memory_message() {
    let ir = host_ir(OBJECT_BYTES, OBJECT_ALIGN, 1);
    let body = function_body(&ir, HOST);
    let compare = defining_line(&body, labels::LL_ARENA_SLOW_NULL);
    assert!(
        compare.contains(&format!("icmp eq ptr %{}, null", labels::LL_ARENA_SLOW_PTR)),
        "the runtime's answer is tested against null — line: {compare}"
    );
    let abort = block_text(&body, labels::LL_ARENA_SLOW_NULL_PANIC);
    assert!(
        abort.contains(&format!("@{}(", symbol::PANIC_MSG)) && abort.contains("unreachable"),
        "the null path aborts and does not return — abort block:\n{abort}"
    );
    assert!(
        ir.contains(abi::ARENA_ALLOC_OUT_OF_MEMORY_MSG),
        "the abort names the arena — IR:\n{ir}"
    );
}

/// Both paths join in one pointer φ: the fast pointer from the hit block, the
/// runtime's from the block the null guard resumed in.
#[test]
fn test_emit_arena_alloc_joins_the_two_paths_in_a_pointer_phi() {
    let body = host_body(OBJECT_BYTES, OBJECT_ALIGN, 1);
    let phi = defining_line(&body, labels::LL_ARENA_PHI);
    assert!(
        phi.contains("phi ptr")
            && phi.contains(&format!(
                "%{}, %{}",
                labels::LL_ARENA_FAST_PTR,
                labels::LL_ARENA_FAST_BB
            ))
            && phi.contains(&format!(
                "%{}, %{}",
                labels::LL_ARENA_SLOW_PTR,
                labels::LL_ARENA_SLOW_NULL_OK
            )),
        "each path contributes its pointer from its own exit block — line: {phi}"
    );
}

/// Every site of a function bumps the same promotable slots; only the slow
/// path's scratch is per site.
#[test]
fn test_emit_arena_alloc_second_site_reuses_the_hot_slots() {
    const SITES: usize = 2;
    let body = host_body(OBJECT_BYTES, OBJECT_ALIGN, SITES);
    for shared in [
        labels::LL_ARENA_CURSOR_SLOT,
        labels::LL_ARENA_BASE_SLOT,
        labels::LL_ARENA_END_SLOT,
    ] {
        assert_eq!(
            allocas_named(&body, shared),
            1,
            "`{shared}` is created once per function — body:\n{body}"
        );
    }
    assert_eq!(
        allocas_named(&body, labels::LL_ARENA_SLOW_CUR),
        SITES,
        "each site owns its scratch cursor — body:\n{body}"
    );
}

/// The round-up follows the object's own alignment, not a blanket chunk
/// alignment, so a small leaf packs at its natural stride.
#[test]
fn test_arena_alloc_of_a_wide_struct_rounds_by_its_own_alignment() {
    let body = wide_object_body();
    let bump = defining_line(&body, labels::LL_ARENA_CUR_BUMPED);
    let aligned = defining_line(&body, labels::LL_ARENA_ALIGNED);
    let new_cur = defining_line(&body, labels::LL_ARENA_NEW_CUR);
    assert!(
        bump.ends_with(&format!(", {}", WIDE_BYTES - 1)),
        "the round-up is the struct's alignment minus one — line: {bump}"
    );
    assert!(
        aligned.ends_with(&format!(", {}", -WIDE_BYTES)),
        "the mask is the struct's alignment — line: {aligned}"
    );
    assert!(
        new_cur.ends_with(&format!(", {WIDE_BYTES}")),
        "the cursor advances by the struct's size — line: {new_cur}"
    );
}
