# 🚨 OVERALL ASSESSMENT: Multi-Module Status

**Date**: 2026-04-06  
**Reviewer**: @coherence architectural agent

---

## Status Summary

| Module | Severity | Blocker | Effort | Go/No-Go |
|--------|----------|---------|--------|----------|
| **axle_codegen** | HIGH | Types + Unsigned | 4 hours | ⚠️ NO-GO: 2 correctness bugs |
| **axle_runtime** | CRITICAL | Empty stub | 2 hours | 💀 NO-GO: Crate is uncommitted |
| **axle_stdlib** | HIGH | Panics + Wrong semantics | 6 hours | ⚠️ NO-GO: 15 defects |
| **Cross-module** | CRITICAL | Symbol linkage | 3 hours | 💀 NO-GO: Build will fail |

---

## The Heartbreaker Defects

These are not future issues. These are bugs in code that is already being compiled and will fail immediately:

### **1. Unsigned Integer Arithmetic Is Completely Broken (CG-006)**

Any Axle program using unsigned types (U8, U16, U32, U64) will compute **wrong answers** silently.

```axle
let x: u64 = 0xFFFFFFFFFFFFFFFF;  // Max u64
let y = x / 2;                   // Should be 0x7FFFFFFFFFFFFFFF
// Actually computes: (signed i64 divide) = negative intermediate
```

**Blocker**: Cannot ship until fixed.

### **2. Integer Type Width Mismatch (CG-005)**

All I8, I16, I32, I64, U8, U16, U32, U64 return an i32(0) as their default value. Functions returning I64 will be initialized with a 32-bit truncated zero.

**Blocker**: Cannot ship until fixed.

### **3. axle_runtime Is an Empty Shell (RT-001)**

The crate owns no code. Every function it's supposed to provide is actually in axle_stdlib or missing entirely. The architectural contract is broken.

**Blocker**: Cannot build until FFI symbols are consolidated.

### **4. FFI Symbols Won't Link (X-001 + X-003)**

axle_codegen declares __axle_sleep and __axle_now but they're in axle_stdlib. axle_codegen doesn't depend on axle_stdlib. The linker will fail.

**Blocker**: Cannot link until dependencies are declared.

### **5. Every Collection Operation Can Panic (STD-002)**

`.lock().unwrap()` on 50+ collection methods. One panicking thread poisons the lock, crashing the entire program.

**Blocker**: Cannot expose to users until fixed.

### **6. Socket Constructor Panics (STD-001)**

```axle
let socket = Socket::new("example.com", 443);  // Panic if server not running
```

Any network code will crash on startup.

**Blocker**: Cannot expose to users until fixed.

---

## Effort Matrix

```
Phase 1: Critical Correctness Fixes
├─ CG-005: Type width mismatch (15 min)
├─ CG-006: Unsigned/signed ops (45 min)
├─ CG-004: Error message preservation (30 min)
├─ RT-001: Consolidate FFI symbols (1 hour)
├─ X-001 + X-003: Add dependencies (15 min)
└─ Total: ~2.5 hours

Phase 2: Safety Violations
├─ STD-001: Socket::new returns AxleResult (30 min)
├─ STD-002: Collections propagate errors (1.5 hours)
├─ STD-010: Socket::close actually closes (20 min)
└─ Total: ~2 hours

Phase 3: Functional Defects
├─ STD-008: Printf formatting (30 min)
├─ STD-009: File handle lifecycle (20 min)
├─ STD-005: Choose sync or async HTTP (1 hour)
├─ X-002: Type stdlib function signatures (1.5 hours)
├─ X-004: Printf format specifiers (45 min)
└─ Total: ~4.25 hours

Phase 4: Architecture & Polish
├─ CG-001: Restrict Codegen public fields (20 min)
├─ CG-002: Extract print_builtin (1 hour)
├─ CG-003: Extract void_function_call (30 min)
├─ CG-007: thiserror CodegenError (20 min)
├─ STD-003: Remove staticlib from workspace (5 min)
├─ STD-004: Remove tokio (5 min)
├─ STD-006: Real atomics (30 min)
├─ STD-012: Rename exit → __axle_exit (10 min)
├─ STD-013: ThreadPoolExecutor or rename (45 min)
├─ Tests & cleanup (1 hour)
└─ Total: ~5 hours

Grand Total: ~13.75 hours
```

---

## Recommended Action Plan

### Tier 1: Unblock Integration (2–3 hours)

**Must complete before any further work**:

1. [ ] Move ffi.rs: axle_stdlib → axle_runtime
2. [ ] Add axle_runtime dep to axle_codegen and axle_stdlib
3. [ ] Fix CG-005 (type width)
4. [ ] Fix CG-006 (unsigned/signed)
5. [ ] Verify `cargo build --workspace` succeeds

**Why**: The build is currently broken. Symbols don't link. Types are wrong.

### Tier 2: Production Safety (2–3 hours)

**Complete before any user-facing code**:

1. [ ] Fix STD-001 (Socket::new)
2. [ ] Fix STD-002 (collection locks)
3. [ ] Fix STD-010 (Socket::close)
4. [ ] Add error preservation (CG-004)
5. [ ] Create STDLIB_FUNCTIONS manifest (X-002)

**Why**: The current code will crash or panic on basic operations.

### Tier 3: Full Integration (4–5 hours)

**Before shipping the first stdlib version**:

1. [ ] Fix STD-008 (printf)
2. [ ] Fix STD-009 (file handles)
3. [ ] Choose HTTP strategy (STD-005)
4. [ ] Fix format specifier mismatch (X-004)
5. [ ] Refactor codegen for readability (CG-002, CG-003)
6. [ ] Implement thiserror (CG-007, STD-007)

### Tier 4: Polish (2–3 hours)

**Nice-to-haves, not blockers**:

1. [ ] Restrict Codegen fields (CG-001)
2. [ ] Remove/use dead constants (CG-009, CG-008)
3. [ ] Clean up tests
4. [ ] Optimize binaries (remove tokio, staticlib)

---

## Red Flags: What Needs Immediate Discussion

1. **HTTP strategy**: Should Axle programs support async? If yes, the entire net.rs module needs redesign.

2. **Collection API**: Should collections return `AxleResult<T>` or panic on lock failure? This changes all signatures.

3. **Stdlib artifact type**: Should the workspace crate produce a staticlib, or only a separate build target?

4. **Symbol naming**: Should runtime symbols be prefixed `__axle_` (reserved for compiler use) or `axle_` (public API)?

These decisions need input from the project leadership before Tier 2 work begins.

---

## Code Quality Observations

### What's Going Right

- **Overall architecture** is sound (L1-L4 layering is clear)
- **Module separation** is good (separate crates for each phase)
- **Type system foundation** is solid (LLVM backend is correct at the high level)
- **Error handling philosophy** is correct (Result + Vec<Error> is the right model)

### What's Going Wrong

- **Spec → Code gap**: The CLAUDE.md spec is comprehensive, but the code was committed before being validated against it
- **Lazy shortcuts**: Unwrap(), panic!(), and Box::leak() scattered throughout
- **Unfinished modules**: axle_runtime was committed as an empty shell
- **Missing invariant docs**: Unsafe code and public APIs lack clear contracts

---

## Risk Assessment

### Build Risk: **CRITICAL**

The workspace will not build cleanly without Tier 1 fixes.

### Runtime Risk: **HIGH**

Programs will crash due to STD-001, STD-002 without Tier 2 fixes.

### Correctness Risk: **CRITICAL**

Programs will compute wrong answers due to CG-005, CG-006.

### Integration Risk: **HIGH**

Stdlib and codegen will fail to link without X-001, X-003 fixes.

---

## Recommendation to Stakeholder

**Status**: 🔴 **NOT READY FOR ANY TESTING**

**Reason**: Two correctness bugs (unsigned arithmetic, type width) will silently corrupt data. One empty module (runtime). Build will not link.

**Timeline to Baseline**:
- **4 hours**: Fix Tier 1 (build unblocking)
- **2 hours**: Fix Tier 2 (safety violations)
- **4 hours**: Fix Tier 3 (full integration)
- **Total**: ~10 hours

**Recommendation**: Allocate 2–3 days (10–15 hours actual engineering time) to bring these modules to a state where integration testing can begin.

---

**Generated by**: @coherence architectural audit  
**Status**: Action items pending  
**Blocking**: All downstream work until Tier 1 is complete
