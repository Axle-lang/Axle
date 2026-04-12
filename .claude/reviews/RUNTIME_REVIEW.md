# 💀 CRITICAL ARCHITECTURAL FAILURE: axle_runtime

**Severity**: **CRITICAL** — Crate is an uncommitted empty shell

**Date**: 2026-04-06  
**Reviewer**: @coherence architectural agent

---

## Executive Summary

The `axle_runtime` crate is **a TODO comment masquerading as an implementation**. It has:

- **18 lines of code**: a crate doc, one function (`pub fn init() { // TODO }`), and a test that asserts nothing
- **Zero dependencies** in Cargo.toml
- **No implementation** of any of the claimed functionality
- **No symbols provided** — the FFI exports that axle_codegen expects (`__axle_sleep`, `__axle_now`, `exit`) are actually in `axle_stdlib/src/ffi.rs`

This violates the project spec's architectural contract. The crate **must either deliver what it claims or be deleted**. Keeping an uncommitted stub in the workspace is a deception that breaks the build graph.

---

## Critical Issue: The Crate Is Empty

**Location**: `crates/axle_runtime/src/lib.rs`

**What's There**:

```rust
//! Axle Runtime — provides malloc, threading, and OS FFI for all Axle programs.

pub fn init() {
    // TODO: Initialize runtime components
}

#[test]
fn test_runtime_init() {
    init();
    // No assertions
}
```

**What's Supposed to Be There** (from CLAUDE.md + 00-SETUP.md):

The runtime should provide:
- Memory allocator functions: `axle_malloc`, `axle_free`
- Threading: thread spawning, mutexes, channels
- Time functions: `__axle_sleep`, `__axle_now`
- Signals and handlers
- Optional: jemalloc or tcmalloc integration

**Reality**: None of this exists.

---

## Critical Issue 2: FFI Symbols Live in the Wrong Crate

**Location**: Architecture violation between axle_codegen and axle_stdlib

### Expected Contract

`axle_codegen/src/runtime.rs` declares LLVM extern references expecting runtime to provide them:

```rust
// Lines 130, 137 in axle_codegen/src/runtime.rs
pub fn declare_sleep(&self) -> FunctionValue {
    self.module.add_function("__axle_sleep", ...)
}

pub fn declare_now(&self) -> FunctionValue {
    self.module.add_function("__axle_now", ...)
}
```

**Implicit contract**: These symbols are provided by `axle_runtime`.

### Actual Reality

These symbols are defined in `axle_stdlib/src/ffi.rs` (lines 48–60):

```rust
#[no_mangle]
pub extern "C" fn __axle_sleep(millis: i64) { ... }

#[no_mangle]
pub extern "C" fn __axle_now() -> i64 { ... }
```

**Consequence**: `axle_codegen` Cargo.toml does **not depend on axle_stdlib**. The linker will fail to find `__axle_sleep` and `__axle_now` when compiling an Axle program.

```
error: undefined reference to '__axle_sleep'
error: undefined reference to '__axle_now'
```

This is not a problem for tomorrow — **this breaks the build today**.

---

## Critical Issue 3: Responsibility Misplacement

The architectural layers are:

```
L1 Domain    — types, traits
L2 App       — business logic
L3 Infra     — concrete implementations (malloc, FFI)
L4 Handlers  — CLI
```

**axle_runtime should be**: L3 Infrastructure, owner of all OS-level runtime operations.

**What actually happened**:
- axle_runtime: Empty shell (L0? ✗)
- axle_stdlib: Contains print, sleep, now, exit functions (should be in runtime)

This is a **layer violation** and **responsibility misplacement**.

---

## Required Refactoring: Fix the Architecture

### Step 1: Move FFI Functions from axle_stdlib to axle_runtime

```bash
mv crates/axle_stdlib/src/ffi.rs crates/axle_runtime/src/ffi.rs
```

### Step 2: Update Cargo.toml

**axle_runtime/Cargo.toml** must declare its dependencies:

```toml
[dependencies]
libc = "0.2"
```

### Step 3: Implement init()

The runtime initializer must at minimum:

```rust
pub fn init() {
    // Set up signal handlers for graceful shutdown
    set_up_signal_handlers();
    
    // Initialize any global state (thread pool, etc.)
    // Initialize the allocator if using custom allocation
}
```

### Step 4: Update Dependency Graph

**axle_stdlib/Cargo.toml** must depend on axle_runtime:

```toml
[dependencies]
axle_runtime = { path = "../axle_runtime" }
```

**axle_codegen/Cargo.toml** must depend on axle_runtime (for link-time symbols):

```toml
[dependencies]
axle_runtime = { path = "../axle_runtime" }
```

### Step 5: Remove Cargo.toml crate-type Pollution

Currently, `axle_stdlib` builds as both `staticlib` and `rlib`. Once FFI moves to `axle_runtime`, only `axle_runtime` needs to build staticlib. Change:

**axle_stdlib/Cargo.toml**:
```toml
# REMOVE: [lib]
# crate-type = ["staticlib", "rlib"]
# Keep only rlib for workspace use
```

**axle_runtime/Cargo.toml**:
```toml
[lib]
crate-type = ["staticlib", "rlib"]  # Runtime produces the linkable artifact
```

---

## Issue RT-004: Test Is a No-Op

**Location**: `src/lib.rs`, test `test_runtime_init` (line 14)

```rust
#[test]
fn test_runtime_init() {
    init();
    // Nothing asserted
}
```

This test passes as long as `init()` doesn't panic. It provides **zero coverage**. Once `init()` is implemented, the test must verify its effects:

```rust
#[test]
fn test_runtime_init() {
    init();
    
    // Verify signal handlers are installed (how?)
    // Verify thread pool is ready (query num_cpus?)
    // Verify allocator is initialized (try malloc?)
}
```

---

## Implementation Checklist

- [ ] Move ffi.rs from axle_stdlib to axle_runtime
- [ ] Add libc to axle_runtime/Cargo.toml
- [ ] Update axle_stdlib/Cargo.toml to depend on axle_runtime
- [ ] Update axle_codegen/Cargo.toml to depend on axle_runtime
- [ ] Implement runtime initialization (signal handlers, thread pool setup)
- [ ] Remove `crate-type = ["staticlib", "rlib"]` from axle_stdlib
- [ ] Add `crate-type = ["staticlib", "rlib"]` to axle_runtime
- [ ] Replace test_runtime_init with real assertions
- [ ] Verify `cargo build --workspace` succeeds
- [ ] Verify linker finds `__axle_sleep`, `__axle_now`, `exit`

---

## Blocking Status

**This crate blocks**:
- axle_codegen linking (missing symbols)
- axle_stdlib from correctly owning runtime responsibilities
- Any integration tests that use `spawn`, `sleep`, or `now`

**Fix Timeline**: These are architectural fixes, not feature additions. Should be resolved before any further work on stdlib.

---

## Why This Matters

The CLAUDE.md spec says:

> "Each module has a corresponding `.claude/docs/NN-MODULE.md` file. Read it completely before coding."

The spec also says:

> "Once validation passes, move to the next phase. Previous modules are locked (only bug fixes)."

**axle_runtime was committed without being validated**. It is an incomplete artifact masquerading as a finished module. This is the **exact opposite** of the spec's contract — specifications are written before code, code is validated before moving on.

The correct action is:
1. Either implement the full runtime module, or
2. Mark it as a stub with clear TODOs, or
3. Delete it entirely and merge its functionality into axle_stdlib temporarily

Keeping an empty crate with a TODO in the workspace **breaks the build contract**.

---

**Generated by**: @coherence architectural audit  
**Priority**: Fix before proceeding with stdlib or codegen integration
