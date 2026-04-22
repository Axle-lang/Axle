//! LLVM value and basic-block label constants.
//!
//! All string literals that appear as `name` arguments to inkwell builder
//! calls are centralised here.  This avoids ad-hoc spellings scattered
//! across 10+ files and makes batch renames a single-line edit.
//!
//! Convention: constants are named `LL_<CONTEXT>` (no dots in Rust idents —
//! the dots are preserved inside the string value for readability in `.ll`).

// ── Allocation ──────────────────────────────────────────────────────────────
pub const LL_HEAP_ALLOC: &str = "heap.alloc";
pub const LL_STACK_ALLOC: &str = "stack.alloc";
pub const LL_ARENA_ALLOC: &str = "arena.alloc";
pub const LL_SHARED_ALLOC: &str = "shared.alloc";
pub const LL_MALLOC_ARR: &str = "malloc.arr";
pub const LL_STRUCT_INIT: &str = "struct.init";
pub const LL_STRUCT_LOAD: &str = "struct.load";

// ── Constructor / destructor ─────────────────────────────────────────────────
pub const LL_CTOR_CALL: &str = "ctor";

// ── Function / entry ─────────────────────────────────────────────────────────
pub const LL_ENTRY_BB: &str = "entry";
pub const LL_CALL: &str = "call";
pub const LL_MCALL: &str = "mcall";

// ── Index / aggregates ───────────────────────────────────────────────────────
pub const LL_INDEX_GEP: &str = "idx";
pub const LL_TUPLE_ALLOCA: &str = "tuple";
pub const LL_ARRAY_ALLOCA: &str = "arr";

// ── Synchronized ─────────────────────────────────────────────────────────────
pub const LL_SYNC_LOCK: &str = "sync.lock";

// ── Loop prefixes (used by HirLoopBuilder, §16.3) ────────────────────────────
pub const LOOP_PREFIX_WHILE: &str = "while";
pub const LOOP_PREFIX_DO: &str = "do";
pub const LOOP_PREFIX_FOR: &str = "for";
pub const LOOP_PREFIX_INFINITE: &str = "loop";

// ── Field / receiver ─────────────────────────────────────────────────────────
pub const LL_RECV_TMP: &str = "recv.tmp";
pub const LL_LV_RECV_TMP: &str = "lv.recv.tmp";
pub const LL_LV_ARR_TMP: &str = "lv.arr.tmp";
pub const LL_ARR_TMP: &str = "arr.tmp";
pub const LL_FIELD_LOAD: &str = "f.load";
pub const LL_IDX_LOAD: &str = "idx.load";
pub const LL_THIS_LOAD: &str = "this.load";

// ── Match ────────────────────────────────────────────────────────────────────
pub const LL_MATCH_MERGE: &str = "match.merge";
pub const LL_MATCH_SLOT: &str = "match.slot";
pub const LL_MATCH_EQ: &str = "match.eq";
pub const LL_MATCH_VAL: &str = "match.val";

// ── String ───────────────────────────────────────────────────────────────────
pub const LL_STR_CONCAT: &str = "str.concat";

// ── Control flow ─────────────────────────────────────────────────────────────
pub const LL_IF_THEN: &str = "if.then";
pub const LL_IF_ELSE: &str = "if.else";
pub const LL_IF_MERGE: &str = "if.merge";
pub const LL_IFX_THEN: &str = "ifx.then";
pub const LL_IFX_ELSE: &str = "ifx.else";
pub const LL_IFX_MERGE: &str = "ifx.merge";
pub const LL_IFX_PHI: &str = "ifx.phi";
pub const LL_WHILE_HEADER: &str = "while.header";
pub const LL_WHILE_BODY: &str = "while.body";
pub const LL_WHILE_EXIT: &str = "while.exit";
pub const LL_FOR_HEADER: &str = "for.header";
pub const LL_FOR_BODY: &str = "for.body";
pub const LL_FOR_UPDATE: &str = "for.update";
pub const LL_FOR_EXIT: &str = "for.exit";
pub const LL_FOR_BIND: &str = "for.bind";
pub const LL_LOOP_BODY: &str = "loop.body";
pub const LL_LOOP_EXIT: &str = "loop.exit";
pub const LL_DO_BODY: &str = "do.body";
pub const LL_DO_COND: &str = "do.cond";
pub const LL_DO_EXIT: &str = "do.exit";
pub const LL_SWITCH_EXIT: &str = "switch.exit";
pub const LL_SWITCH_DEFAULT: &str = "switch.default";
pub const LL_LOGIC_RHS: &str = "logic.rhs";
pub const LL_LOGIC_MERGE: &str = "logic.merge";
pub const LL_LOGIC_PHI: &str = "logic.phi";

// ── I/O ──────────────────────────────────────────────────────────────────────
pub const LL_PRINT_SEXT: &str = "print.sext";
pub const LL_PRINT_FPEXT: &str = "print.fpext";
pub const LL_PTR_INT: &str = "ptr.int";
pub const LL_PRINTLN_NL: &str = "println.nl";

// ── Assignment / lvalue ──────────────────────────────────────────────────────
pub const LL_LV_IDX: &str = "lv.idx";
pub const LL_ALLOC_SIZE: &str = "alloc.size";
pub const LL_CPD_LOAD: &str = "cpd.load";
pub const LL_ID_LOAD: &str = "id.load";
pub const LL_ADDROF_TMP: &str = "addrof.tmp";

// ── Memory ───────────────────────────────────────────────────────────────────
pub const LL_FREE_CALL: &str = "free.call";
pub const LL_THROW_CALL: &str = "throw.call";
pub const LL_REFCOUNT_INC: &str = "rc.inc";
pub const LL_REFCOUNT_DEC: &str = "rc.dec";

// ── Aggregates ───────────────────────────────────────────────────────────────
pub const LL_TUPLE_LOAD: &str = "tuple.load";
pub const LL_ARR_LOAD: &str = "arr.load";

// ── Indexed label factories ──────────────────────────────────────────────────
// Format strings that previously lived inline in the lowerers. Keeps the
// spelling convention ("match.arm0", "switch.case.3", …) enforced in one place.

pub fn ll_match_arm(i: usize) -> String {
    format!("match.arm{}", i)
}

pub fn ll_match_next(i: usize) -> String {
    format!("match.next{}", i)
}

pub fn ll_switch_case(i: usize) -> String {
    format!("switch.case.{}", i)
}

pub fn ll_load_local(id: u32) -> String {
    format!("load.local.{}", id)
}

pub fn ll_load_param(id: u32) -> String {
    format!("load.param.{}", id)
}

pub fn ll_tuple_field(i: usize) -> String {
    format!("t.{}", i)
}

pub fn ll_array_elem(i: usize) -> String {
    format!("a.{}", i)
}

pub fn ll_field_gep(i: u32) -> String {
    format!("f.{}", i)
}

pub fn ll_struct_init_gep(i: u32) -> String {
    format!("init.{}", i)
}

pub fn ll_string_global(id: u32) -> String {
    format!(".str.{}", id)
}
