//! Shape tests for the allocation lowering: the strategy → runtime-symbol table,
//! the `AllocSite` carrier every allocation path receives, and the emission of
//! the owned-object and array releases. Each IR assertion reads the body of one
//! function, so a symbol another function declares cannot satisfy it.

use axle_common::abi::symbol;
use axle_common::limits::ARRAY_HEADER_SIZE;
use axle_diagnostics::Span;
use axle_hir::{
    ArenaId, ArrayElementCleanup, CtorDisposition, FunctionId, HirAllocStrategy, HirAllocation,
    HirArenaAllocation, HirBlock, HirExpr, HirExprKind, HirField, HirFunction, HirFunctionKind,
    HirNodeId, HirParameter, HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef, ParamId,
    TypeId, Visibility,
};

use axle_codegen_kernel::ir::Context;

use crate::hir_codegen::alloc::site::AllocSite;
use crate::hir_codegen::alloc::tier_resolver::{resolve_tier, TierKind};
use crate::hir_codegen::compile_hir_to_module;
use crate::labels;

/// The byte count a recorded huge-tier release carries into its call.
const RECORDED_HUGE_BYTES: u64 = 4096;

fn sp() -> Span {
    Span::dummy()
}

/// The body of `@name`, from its `define` line to the closing brace.
fn function_body(ir: &str, name: &str) -> String {
    let header = format!("@{name}(");
    let mut inside = false;
    let mut body = String::new();
    for line in ir.lines() {
        if !inside {
            inside = line.starts_with("define ") && line.contains(&header);
            continue;
        }
        if line == "}" {
            break;
        }
        body.push_str(line);
        body.push('\n');
    }
    assert!(
        !body.is_empty(),
        "no definition of @{name} in the IR:\n{ir}"
    );
    body
}

/// Compiles `hir` and answers the module's IR text, after verifying it.
fn module_ir(hir: &HirProgram) -> String {
    let ctx = Context::new();
    let module = compile_hir_to_module(hir, &ctx, "t").expect("the program compiles");
    module.verify().expect("the emitted IR verifies");
    module.ir_text()
}

/// `class Cell { n : i32 }` with no constructor and no destructor.
fn add_cell_class(hir: &mut HirProgram) -> TypeId {
    hir.add_type(HirTypeDef::Class {
        name: "Cell".into(),
        base: None,
        traits: vec![],
        fields: vec![HirField {
            name: "n".into(),
            ty: HirType::I32,
            span: sp(),
            visibility: Visibility::Public,
        }],
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: sp(),
        facts: Default::default(),
    })
}

fn allocation(ty: TypeId, ctor: CtorDisposition, ctor_fid: Option<FunctionId>) -> HirAllocation {
    HirAllocation {
        ty,
        args: vec![],
        strategy: HirAllocStrategy::default(),
        ctor,
        escape: Default::default(),
        unwind: Default::default(),
        ctor_fid,
    }
}

fn ptr_param() -> HirParameter {
    HirParameter {
        id: ParamId::new(0),
        name: "p".into(),
        ty: HirType::Ptr(None),
        ..Default::default()
    }
}

fn ptr_param_expr() -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::Ptr(None),
        HirExprKind::Param(ParamId::new(0)),
    )
}

/// A `Unit` function named `name` whose body is one statement.
fn one_stmt_fn(name: &str, params: Vec<HirParameter>, stmt: HirStmt) -> HirFunction {
    HirFunction {
        name: name.into(),
        params,
        return_type: HirType::Unit,
        effective_return_type: HirType::Unit,
        body: HirBlock::new(vec![stmt], sp()),
        span: sp(),
        ..Default::default()
    }
}

// ─────────────────────────────────────────────────────────────────
// Strategy → runtime tier table
// ─────────────────────────────────────────────────────────────────

/// A libc `malloc` strategy owns a buffer on the libc tier.
#[test]
fn test_resolve_tier_libc_malloc_maps_to_malloc_on_the_libc_tier() {
    let ops =
        resolve_tier(HirAllocStrategy::LibcMalloc).expect("a libc malloc strategy owns a buffer");
    assert_eq!(ops.kind, TierKind::Libc);
    assert_eq!(ops.allocator, symbol::MALLOC);
}

/// A zeroed libc strategy takes `calloc`, so the zero fill is the allocator's.
#[test]
fn test_resolve_tier_libc_calloc_maps_to_calloc_on_the_libc_tier() {
    let ops =
        resolve_tier(HirAllocStrategy::LibcCalloc).expect("a libc calloc strategy owns a buffer");
    assert_eq!(ops.kind, TierKind::Libc);
    assert_eq!(ops.allocator, symbol::CALLOC);
}

/// The huge tier allocates through the mapping allocator and releases by size.
#[test]
fn test_resolve_tier_huge_alloc_maps_to_the_huge_allocator() {
    let ops = resolve_tier(HirAllocStrategy::HugeAlloc).expect("a huge strategy owns a buffer");
    assert_eq!(ops.kind, TierKind::Huge);
    assert_eq!(ops.allocator, symbol::HUGE_ALLOC);
    assert!(ops.is_huge());
}

#[test]
fn test_resolve_tier_huge_calloc_maps_to_the_zeroing_huge_allocator() {
    let ops = resolve_tier(HirAllocStrategy::HugeCalloc).expect("a huge strategy owns a buffer");
    assert_eq!(ops.kind, TierKind::Huge);
    assert_eq!(ops.allocator, symbol::HUGE_CALLOC);
}

/// A refcounted buffer takes the shared tier, whose header sits in front of the
/// allocator's own.
#[test]
fn test_resolve_tier_shared_alloc_maps_to_the_refcounted_tier() {
    let ops = resolve_tier(HirAllocStrategy::SharedAlloc).expect("a shared strategy owns a buffer");
    assert_eq!(ops.kind, TierKind::Shared);
    assert_eq!(ops.allocator, symbol::SHARED_ALLOC);
}

/// Storage-only strategies have no runtime allocator; mapping one to libc would
/// free a stack slot or an arena chunk through `free`.
#[test]
fn test_resolve_tier_storage_only_strategies_own_no_runtime_buffer() {
    for strategy in [
        HirAllocStrategy::StackAlloca,
        HirAllocStrategy::ArenaBump,
        HirAllocStrategy::StdlibFfiHandle,
    ] {
        assert!(
            resolve_tier(strategy).is_err(),
            "{strategy:?} owns no runtime buffer"
        );
    }
}

/// Every tier prefixes a dynamic array with the same header the length reads use.
#[test]
fn test_resolve_tier_header_size_is_the_array_header_size() {
    let ops = resolve_tier(HirAllocStrategy::LibcMalloc).expect("a libc strategy owns a buffer");
    assert_eq!(ops.header_size, ARRAY_HEADER_SIZE);
}

#[test]
fn test_tier_ops_is_huge_is_false_on_the_libc_tier() {
    let ops = resolve_tier(HirAllocStrategy::LibcMalloc).expect("a libc strategy owns a buffer");
    assert!(!ops.is_huge());
}

// ─────────────────────────────────────────────────────────────────
// AllocSite carrier
// ─────────────────────────────────────────────────────────────────

#[test]
fn test_alloc_site_new_carries_the_stamped_constructor_id() {
    let node = allocation(
        TypeId::new(1),
        CtorDisposition::Invoked,
        Some(FunctionId::new(4)),
    );
    let site = AllocSite::new(&node);
    assert_eq!(site.ctor_fid.map(|fid| fid.0), Some(4));
    assert_eq!(site.ty.0, 1);
}

/// The disposition travels with the site: a spliced constructor must not be
/// called again, and the site has to say so.
#[test]
fn test_alloc_site_new_carries_the_stamped_ctor_disposition() {
    let node = allocation(TypeId::new(1), CtorDisposition::InlinedAtSite, None);
    let site = AllocSite::new(&node);
    assert_eq!(site.ctor, CtorDisposition::InlinedAtSite);
}

/// An arena node carries its own disposition into the site, with the finalizer
/// it registers.
#[test]
fn test_alloc_site_arena_carries_the_disposition_and_the_finalizer() {
    let node = HirArenaAllocation {
        ty: TypeId::new(1),
        args: vec![],
        arena: ArenaId::new(0),
        strategy: HirAllocStrategy::ArenaBump,
        unwind: Default::default(),
        finalizer: Some(FunctionId::new(9)),
        ctor_fid: None,
        ctor: CtorDisposition::InlinedAtSite,
    };
    let site = AllocSite::arena(&node);
    assert_eq!(site.ctor, CtorDisposition::InlinedAtSite);
    assert_eq!(site.finalizer.map(|fid| fid.0), Some(9));
}

/// A bare call names its constructor call through `invoked` rather than
/// inheriting a disposition.
#[test]
fn test_alloc_site_invoked_always_emits_the_constructor() {
    let node = allocation(TypeId::new(1), CtorDisposition::NoConstructor, None);
    let site = AllocSite::invoked(TypeId::new(1), &[], node.unwind.replay(), None);
    assert!(site.ctor.emits_call());
}

/// Only an arena object hands its destructor to the allocator; a heap site that
/// starts with one would register a teardown the scope exit also runs.
#[test]
fn test_alloc_site_new_starts_without_a_finalizer() {
    let node = allocation(
        TypeId::new(1),
        CtorDisposition::Invoked,
        Some(FunctionId::new(4)),
    );
    let site = AllocSite::new(&node);
    assert!(site.finalizer.is_none());
}

// ─────────────────────────────────────────────────────────────────
// Per-tier emission
// ─────────────────────────────────────────────────────────────────

/// A heap object takes its storage from `malloc`, never from the refcounted
/// allocator, so its release is the libc one.
#[test]
fn test_heap_alloc_draws_storage_from_malloc_not_the_shared_allocator() {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::HeapOwned(Box::new(HirType::User(cell))),
        HirExprKind::HeapAlloc(allocation(cell, CtorDisposition::Invoked, None)),
    );
    hir.push_function(one_stmt_fn(
        "make",
        vec![],
        HirStmt::new(HirStmtKind::Expression(alloc), sp()),
    ));
    let body = function_body(&module_ir(&hir), "make");
    assert!(
        body.contains(&format!("@{}(", symbol::MALLOC)),
        "a heap object is allocated with malloc — body:\n{body}"
    );
    assert!(
        !body.contains(symbol::SHARED_ALLOC),
        "a heap object never takes the refcounted allocator — body:\n{body}"
    );
}

#[test]
fn test_shared_alloc_draws_storage_from_the_refcounted_allocator() {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::HeapShared(Box::new(HirType::User(cell))),
        HirExprKind::SharedAlloc(allocation(cell, CtorDisposition::Invoked, None)),
    );
    hir.push_function(one_stmt_fn(
        "make",
        vec![],
        HirStmt::new(HirStmtKind::Expression(alloc), sp()),
    ));
    let body = function_body(&module_ir(&hir), "make");
    assert!(
        body.contains(&format!("@{}(", symbol::SHARED_ALLOC)),
        "a shared object is allocated by the refcounted allocator — body:\n{body}"
    );
    assert!(
        !body.contains(&format!("@{}(", symbol::MALLOC)),
        "a shared object is not a malloc'd block — body:\n{body}"
    );
}

/// A stack object lives in an entry-block alloca of its frame and no heap call
/// reaches it.
#[test]
fn test_stack_alloc_takes_an_alloca_and_no_heap_call() {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::User(cell),
        HirExprKind::StackAlloc(allocation(cell, CtorDisposition::Invoked, None)),
    );
    hir.push_function(one_stmt_fn(
        "make",
        vec![],
        HirStmt::new(HirStmtKind::Expression(alloc), sp()),
    ));
    let body = function_body(&module_ir(&hir), "make");
    assert!(
        body.contains("= alloca"),
        "a stack object is an alloca — body:\n{body}"
    );
    assert!(
        !body.contains(&format!("@{}(", symbol::MALLOC)),
        "a stack object never reaches malloc — body:\n{body}"
    );
}

/// A class without a destructor is freed with no destructor call, as a plain
/// owned object.
#[test]
fn test_drop_owned_object_without_destructor_releases_with_free_only() {
    let body = function_body(&module_ir(&owned_object_program(false)), "release");
    assert!(
        body.contains(&format!("@{}(", symbol::FREE)),
        "the allocation is freed — body:\n{body}"
    );
    assert!(
        !body.contains("Cell::__dtor"),
        "a class with no destructor calls none — body:\n{body}"
    );
}

/// The destructor runs over the object before its storage is released.
#[test]
fn test_drop_owned_object_runs_the_destructor_before_the_free() {
    let body = function_body(&module_ir(&owned_object_program(true)), "release");
    let destructor_at = body
        .find("@\"Cell::__dtor\"(")
        .unwrap_or_else(|| panic!("the destructor is called — body:\n{body}"));
    let free_at = body
        .find(&format!("@{}(", symbol::FREE))
        .unwrap_or_else(|| panic!("the storage is freed — body:\n{body}"));
    assert!(
        destructor_at < free_at,
        "the destructor must see the object before free reclaims it — body:\n{body}"
    );
}

/// `Cell` with an optional destructor, released through `DropOwnedObject`.
fn owned_object_program(with_destructor: bool) -> HirProgram {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);
    if with_destructor {
        hir.push_function(HirFunction {
            name: "Cell::__dtor".into(),
            kind: HirFunctionKind::Destructor {
                class: cell,
                self_param: ParamId::new(0),
            },
            params: vec![ptr_param()],
            return_type: HirType::Unit,
            effective_return_type: HirType::Unit,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        });
    }
    let release = HirStmt::new(
        HirStmtKind::DropOwnedObject {
            class_id: Some(cell),
            ptr: ptr_param_expr(),
            nullable: false,
        },
        sp(),
    );
    hir.push_function(one_stmt_fn("release", vec![ptr_param()], release));
    hir
}

/// The release of a dynamic array guards its base against a null buffer: a
/// released field clears its slot, so a second release finds null.
#[test]
fn test_drop_array_guards_the_release_against_a_null_buffer() {
    let release = HirStmt::new(
        HirStmtKind::DropArray {
            ptr: ptr_param_expr(),
            has_header: false,
            free_size: None,
        },
        sp(),
    );
    let mut hir = HirProgram::new();
    hir.push_function(one_stmt_fn("release_arr", vec![ptr_param()], release));
    let body = function_body(&module_ir(&hir), "release_arr");
    assert!(
        body.contains(&format!("{}:", labels::LL_ARR_FREE_WORK_BB)),
        "the release is entered only past a null test — body:\n{body}"
    );
}

/// A buffer whose size was recorded is returned to the huge tier with that size.
#[test]
fn test_drop_array_with_a_recorded_size_releases_through_the_huge_tier() {
    let release = HirStmt::new(
        HirStmtKind::DropArray {
            ptr: ptr_param_expr(),
            has_header: false,
            free_size: Some(RECORDED_HUGE_BYTES),
        },
        sp(),
    );
    let mut hir = HirProgram::new();
    hir.push_function(one_stmt_fn("release_arr", vec![ptr_param()], release));
    let body = function_body(&module_ir(&hir), "release_arr");
    assert!(
        body.contains(&format!("@{}(", symbol::HUGE_FREE)),
        "a recorded size takes the huge tier — body:\n{body}"
    );
    assert!(
        body.contains(&format!("i64 {RECORDED_HUGE_BYTES}")),
        "the huge release names the recorded size — body:\n{body}"
    );
}

/// Without a recorded size the buffer came from libc, and libc releases it.
#[test]
fn test_drop_array_without_a_recorded_size_releases_through_libc_free() {
    let release = HirStmt::new(
        HirStmtKind::DropArray {
            ptr: ptr_param_expr(),
            has_header: false,
            free_size: None,
        },
        sp(),
    );
    let mut hir = HirProgram::new();
    hir.push_function(one_stmt_fn("release_arr", vec![ptr_param()], release));
    let body = function_body(&module_ir(&hir), "release_arr");
    assert!(
        body.contains(&format!("@{}(", symbol::FREE)),
        "a libc buffer is freed by free — body:\n{body}"
    );
    assert!(
        !body.contains(&format!("@{}(", symbol::HUGE_FREE)),
        "a libc buffer never reaches the huge release — body:\n{body}"
    );
}

/// A `string` element walk releases each non-null slot with the string release.
#[test]
fn test_free_array_string_cleanup_releases_each_slot_with_string_free() {
    let release = HirStmt::new(
        HirStmtKind::FreeArray {
            ptr: ptr_param_expr(),
            element_cleanup: ArrayElementCleanup::FreeString,
        },
        sp(),
    );
    let mut hir = HirProgram::new();
    hir.push_function(one_stmt_fn("free_strings", vec![ptr_param()], release));
    let body = function_body(&module_ir(&hir), "free_strings");
    assert!(
        body.contains(&format!("@{}(", symbol::STRING_FREE)),
        "each owned string slot is released — body:\n{body}"
    );
}

/// With no element cleanup there is nothing to walk: the buffer is released
/// without a loop over its slots.
#[test]
fn test_free_array_without_element_cleanup_emits_no_slot_walk() {
    let release = HirStmt::new(
        HirStmtKind::FreeArray {
            ptr: ptr_param_expr(),
            element_cleanup: ArrayElementCleanup::None,
        },
        sp(),
    );
    let mut hir = HirProgram::new();
    hir.push_function(one_stmt_fn("free_plain", vec![ptr_param()], release));
    let body = function_body(&module_ir(&hir), "free_plain");
    assert!(
        !body.contains(&format!("{}:", labels::LL_ARR_FREE_HEADER_BB)),
        "no slot walk without a per-element cleanup — body:\n{body}"
    );
    assert!(
        body.contains(&format!("@{}(", symbol::FREE)),
        "the buffer is still released — body:\n{body}"
    );
}

/// The slot walk stops at the header's length as a signed quantity, so a
/// corrupted length with its top bit set ends the walk at once.
#[test]
fn test_free_array_slot_walk_compares_the_length_signed() {
    let release = HirStmt::new(
        HirStmtKind::FreeArray {
            ptr: ptr_param_expr(),
            element_cleanup: ArrayElementCleanup::FreeString,
        },
        sp(),
    );
    let mut hir = HirProgram::new();
    hir.push_function(one_stmt_fn("free_strings", vec![ptr_param()], release));
    let body = function_body(&module_ir(&hir), "free_strings");
    assert!(
        body.contains("icmp slt i64"),
        "the walk compares its index with a signed less-than — body:\n{body}"
    );
}
