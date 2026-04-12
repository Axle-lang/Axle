# 🔥 BRUTAL STDLIB REVIEW: axle_stdlib

**Severity**: **HIGH** — 15 production-blocking defects, multiple S1 violations

**Date**: 2026-04-06  
**Reviewer**: @coherence architectural agent

---

## Executive Summary

`axle_stdlib` is in a pre-alpha state with **critical safety violations** that would cause crashes or undefined behavior in production code:

- **Every collection operation can panic** — `.lock().unwrap()` throughout
- **Socket constructor panics** on a missing server — no error handling whatsoever
- **False atomic semantics** — `AtomicInteger` uses a Mutex, not atomics
- **Broken socket close** — doesn't actually close the socket
- **Non-functional printf** — accepts format but ignores arguments
- **Wrong async/blocking model** — mixing `reqwest::blocking` with hidden tokio
- **Violates core.md rules** — unwrap(), panic!(), ignored errors

This crate **cannot be exposed to users** in its current state. Every one of these issues will cause production failures.

---

## S1 CRITICAL VIOLATIONS (Will Cause Crashes)

### **STD-001: Socket::new() Panics on Startup**

**Location**: `src/net.rs`, lines 24–29

```rust
pub fn new(host: &str, port: u16) -> Self {
    let stream = TcpStream::connect((host, port))
        .unwrap_or_else(|_| {
            panic!("Failed to connect to {}:{}", host, port);
        });
    // ...
}
```

**The Crime**:

This is a **public constructor**. Any code that instantiates a Socket will crash if:
- The server is not running
- The port is wrong
- Network is unavailable
- Firewall blocks the connection

**Impact**: An Axle program that tries to create a Socket will immediately panic and terminate.

```axle
// User code
let socket = Socket::new("example.com", 443);  // What if port is closed?
// CRASH: panicked on unwrap_or_else
```

**The Comment Says**:
```rust
// Placeholder — will fail until actual server is available. This is OK for this test phase.
```

**This is a LIE**. This is committed production code in the workspace. "Test phase" does not justify panic in a public API.

**Fix**: Return `AxleResult<Self>`:

```rust
pub fn new(host: &str, port: u16) -> AxleResult<Self> {
    // Don't connect yet — just store the host/port
    Ok(Self {
        host: host.to_string(),
        port,
        stream: None,  // Lazy connect on first use
    })
}

pub fn connect(&mut self) -> AxleResult<()> {
    let stream = TcpStream::connect((self.host.as_str(), self.port))
        .map_err(|e| AxleError::Network(format!("Connection failed: {}", e)))?;
    self.stream = Some(Arc::new(Mutex::new(stream)));
    self.connected = true;
    Ok(())
}
```

---

### **STD-002: Every Collection Operation Can Panic (Mutex Poisoning)**

**Location**: `src/collections.rs`, **every method on ArrayList, HashMap, HashSet**

**Example** (ArrayList::add):

```rust
pub fn add(&self, item: T) {
    let mut data = self.data.lock().unwrap();  // Panics if poisoned
    // ...
}
```

Repeated 50+ times across the three collection types.

**The Problem**:

`.lock().unwrap()` panics if the Mutex is poisoned. Mutex poisoning occurs if any thread panics while holding the lock. Example:

```rust
let list = ArrayList::new();

spawn {
    list.add(item);  // Thread panics inside the lock
};

// Main thread:
list.add(other);  // PANIC: "poisoned lock" — fatal
```

**core.md violation**: Section 2.1 forbids `unwrap()` in production code. Collections are a fundamental data structure — they cannot panic.

**Impact**: A single panic in any thread holding a collection lock will crash the entire program.

**Fix**: Propagate the error:

```rust
pub fn add(&self, item: T) -> AxleResult<()> {
    let mut data = self.data.lock()
        .map_err(|_| AxleError::Threading("collection lock poisoned".into()))?;
    // ... actual work
    Ok(())
}
```

**Refactor all method signatures**:
- `add(T)` → `add(T) -> AxleResult<()>`
- `get(long) -> T` → `get(long) -> AxleResult<T>`
- `remove(long)` → `remove(long) -> AxleResult<()>`

---

### **STD-010: Socket::close() Doesn't Close the Socket**

**Location**: `src/net.rs`, lines 77–80

```rust
pub fn close(&mut self) -> AxleResult<()> {
    self.connected = false;
    Ok(())
}
```

**The Crime**: The socket remains open at the OS level. The TCP connection is **not terminated**. Callers expect `close()` to release the file descriptor, but it doesn't.

```axle
socket.close();  // User thinks the connection is closed
// But the OS still has the socket open, leaking the fd
```

**Impact**: File descriptor leaks. In a long-running server, repeatedly opening and "closing" sockets will exhaust the system's fd limit.

**Fix**: Call the OS shutdown:

```rust
pub fn close(&mut self) -> AxleResult<()> {
    if let Some(stream) = self.stream.take() {
        let _ = stream.lock()
            .map_err(|_| AxleError::Threading("lock poisoned".into()))?
            .shutdown(std::net::Shutdown::Both)
            .map_err(|e| AxleError::Network(format!("Shutdown failed: {}", e)))?;
    }
    self.connected = false;
    Ok(())
}
```

---

### **STD-008: PrintWriter::printf Ignores Arguments (Silent Wrong Output)**

**Location**: `src/io.rs`, lines 203–206

```rust
pub fn printf(&self, format: &str, _args: &[&dyn Display]) -> AxleResult<()> {
    self.println(format)  // IGNORES _args completely
}
```

**The Crime**: The function accepts format string and arguments but throws away the arguments.

```rust
writer.printf("%s %d", &[&"hello", &42])?;
// Output: "%s %d" (literal format string)
// Expected: "hello 42"
```

**This is a silent correctness bug**. No error, no warning — just wrong output.

**Fix**: Either implement proper formatting or remove the method:

```rust
// Option 1: Implement formatting
pub fn printf(&self, format: &str, args: &[&dyn Display]) -> AxleResult<()> {
    let mut result = format.to_string();
    for (i, arg) in args.iter().enumerate() {
        result = result.replacen(&format!("{{{}}", i), &arg.to_string(), 1);
    }
    self.print(&result)
}

// Option 2: Remove the method, force callers to pre-format
// (Simpler, but less convenient)
```

---

### **STD-009: PrintWriter::file Opens File Twice (Dead Code)**

**Location**: `src/io.rs`, lines 160–173

```rust
pub fn file(path: &str) -> AxleResult<Self> {
    // This opens the file and immediately drops it
    let _file = File::create(path).map_err(|e| AxleError::Io(e.to_string()))?;
    
    // ... but then subsequent writes reopen the file
    Ok(Self {
        file_path: Some(path.to_string()),
        // stream is not stored
    })
}
```

The constructor opens the file and **throws it away immediately** (underscore prefix signals intentional discard). Every subsequent `print()` or `println()` call then re-opens the file via OpenOptions. This is:

1. **Wasteful** — file opened twice
2. **Dead code** — the initial open does nothing
3. **Incorrect** — append mode semantics are wrong if the file is constantly reopened

**Fix**: Keep the opened file handle:

```rust
pub fn file(path: &str) -> AxleResult<Self> {
    let file = File::create(path)
        .map_err(|e| AxleError::Io(e.to_string()))?;
    Ok(Self {
        file_path: Some(path.to_string()),
        stream: Some(Arc::new(Mutex::new(file))),
    })
}
```

---

## HIGH-SEVERITY ARCHITECTURAL ISSUES

### **STD-003: crate-type = ["staticlib", "rlib"] Creates Wrong Artifact**

**Location**: `Cargo.toml`, lines 7–8

```toml
[lib]
crate-type = ["staticlib", "rlib"]
```

**The Problem**:

This crate builds to **both** a static C library AND a Rust library. This forces every workspace consumer to link against a 3MB+ staticlib containing:

- `tokio` full runtime
- `reqwest` (blocking + async)
- `crossbeam` (data structures)
- `parking_lot` (synchronization)
- All transitive dependencies

**Why This Is Wrong**:

1. **axle_codegen** does not use axle_stdlib, yet must carry it as a linked artifact
2. **A user Axle program** that doesn't use async still links the full tokio runtime
3. **The compiler's build** is bloated by artifacts it doesn't need

**Architectural Reality**:

```
L1: axle_ast
L2: axle_parser
L3: axle_sema
   ↓ uses
L4: axle_codegen
   ↓ does NOT use
   × axle_stdlib (unnecessary dependency)
   ↓ uses
L5: axle_cli
```

The `axle_cli` uses `axle_stdlib` internally for dev tools, but `axle_codegen` does not.

**Fix**: Only `axle_stdlib` should produce staticlib, and only when explicitly building the user-facing stdlib. The workspace's internal rlib is sufficient:

```toml
# axle_stdlib/Cargo.toml
[lib]
crate-type = ["rlib"]  # Workspace use only

# Create a separate build target for staticlib if needed
# (separate Cargo.toml or a feature gate)
```

---

### **STD-004: tokio = { version = "1", features = ["full"] } Is Unused**

**Location**: `Cargo.toml`, dependency section

```toml
tokio = { version = "1", features = ["full"] }
```

**The Problem**:

This pulls in the **full async runtime** with all features. But:

1. **`concurrent.rs` doesn't use tokio at all** — it uses `std::thread` and `crossbeam`
2. **`net.rs` uses `reqwest::blocking`** — which internally spawns its own tokio runtime
3. **`io.rs` doesn't touch async**

The dependency is **dead weight**.

**Impact**:

- Every staticlib artifact includes a 500KB+ tokio runtime
- Build time is longer
- Link time is longer
- Binary size is larger

**Fix**: Remove it:

```toml
# [tokio = "1"] — DELETE THIS LINE
```

If async support is truly needed, it should be behind a feature gate:

```toml
tokio = { version = "1", features = ["full"], optional = true }

[features]
async_support = ["tokio"]
```

---

### **STD-005: reqwest::blocking Is the Wrong API (Hidden tokio Spawn)**

**Location**: `src/net.rs`, lines 144–186

```rust
pub fn get(url: &str) -> AxleResult<String> {
    let client = reqwest::blocking::Client::new();
    let response = client.get(url).send()
        .map_err(|e| AxleError::Network(e.to_string()))?;
    // ...
}
```

**The Problem**:

Every call to `reqwest::blocking::Client::new()` internally **creates and spins up a tokio runtime**. This means:

1. Every HTTP request spawns a full runtime just to block on it (wasteful)
2. If the caller is already in a tokio::spawn context, **this will deadlock**
3. The API pretends to be sync but has hidden async underneath

**Example of Deadlock**:

```axle
spawn async {
    let body = HttpClient::get("example.com")?;  // Inside async context
    // reqwest::blocking tries to block_on tokio but tokio is already running
    // DEADLOCK
}
```

**Fix**: Choose one strategy:

**Option A**: Pure sync (use `ureq` instead):

```toml
# Remove reqwest, add:
ureq = "2.9"
```

```rust
pub fn get(url: &str) -> AxleResult<String> {
    let response = ureq::get(url).call()
        .map_err(|e| AxleError::Network(e.to_string()))?;
    response.into_string()
        .map_err(|e| AxleError::Network(e.to_string()))
}
```

**Option B**: Pure async (expose async functions):

```rust
pub async fn get(url: &str) -> AxleResult<String> {
    let client = reqwest::Client::new();
    let response = client.get(url).send().await
        .map_err(|e| AxleError::Network(e.to_string()))?;
    response.text().await
        .map_err(|e| AxleError::Network(e.to_string()))
}
```

Pick one and commit to it. **Do not mix blocking and async.**

---

### **STD-006: AtomicInteger Uses Mutex, Not Atomics (False Semantics)**

**Location**: `src/concurrent.rs`, lines 215–265

```rust
pub struct AtomicInteger {
    value: Arc<Mutex<i32>>,
}

impl AtomicInteger {
    pub fn get(&self) -> i32 {
        *self.value.lock().unwrap()  // LOCK for every read
    }
    
    pub fn set(&self, value: i32) {
        *self.value.lock().unwrap() = value;  // LOCK for every write
    }
    
    pub fn increment(&self) -> i32 {
        let mut v = self.value.lock().unwrap();
        *v += 1;
        *v
    }
}
```

**The Crime**: The type is named `AtomicInteger` but is implemented with a `Mutex<i32>`. This is **semantically false**:

1. **Performance lie**: Callers choose `AtomicInteger` for performance (lock-free operations). A mutex introduces kernel context switches.
2. **Synchronization lie**: Atomics are wait-free; Mutex operations can block indefinitely. The synchronization properties are completely different.
3. **Deadlock risk**: Every operation acquires a lock. Nested operations (e.g., inside a lock guard) will deadlock.

**Why This Matters**:

```rust
let count = Arc::new(AtomicInteger::new(0));

// Spawn 100 threads, each incrementing 1000 times
for _ in 0..100 {
    let c = Arc::clone(&count);
    spawn(move || {
        for _ in 0..1000 {
            c.increment();  // Each increment acquires/releases a Mutex lock
        }
    });
}
// 100,000 lock acquisitions with contention — TERRIBLE performance
```

With a real atomic:

```rust
for _ in 0..100 {
    let c = Arc::clone(&count);
    spawn(move || {
        for _ in 0..1000 {
            c.increment();  // 1 CPU instruction, zero locks
        }
    });
}
// Blazingly fast, truly lock-free
```

**Fix**: Use `std::sync::atomic::AtomicI32`:

```rust
pub struct AtomicInteger {
    value: Arc<std::sync::atomic::AtomicI32>,
}

impl AtomicInteger {
    pub fn get(&self) -> i32 {
        self.value.load(std::sync::atomic::Ordering::SeqCst)
    }
    
    pub fn set(&self, value: i32) {
        self.value.store(value, std::sync::atomic::Ordering::SeqCst);
    }
    
    pub fn increment(&self) -> i32 {
        (self.value.fetch_add(1, std::sync::atomic::Ordering::SeqCst)) + 1
    }
}
```

No locks, no panics, true atomic semantics.

---

### **STD-007: AxleError Doesn't Implement Standard Error Traits**

**Location**: `src/errors.rs`

**Problem**: The error type manually implements `Display` and `std::error::Error` but has no `From` implementations for other error types. Every error conversion must be manual `.map_err(|e| AxleError::Network(e.to_string()))`.

**Example** (repeated 30+ times):

```rust
let response = client.get(url).send()
    .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))?;
```

The `.to_string()` loses the typed error. A correct `From<reqwest::Error>` impl would preserve it:

```rust
impl From<reqwest::Error> for AxleError {
    fn from(e: reqwest::Error) -> Self {
        AxleError::Network(e.to_string())
    }
}
```

Then the code becomes:

```rust
let response = client.get(url).send()?;  // Auto-converts via From
```

**Fix**: Use `thiserror`:

```rust
#[derive(Debug, thiserror::Error)]
pub enum AxleError {
    #[error("Network error: {0}")]
    Network(#[from] reqwest::Error),
    
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    
    #[error("Threading error: {0}")]
    Threading(String),
}
```

---

## MEDIUM-SEVERITY ISSUES

### **STD-011: Collections Wrap Data in Arc<Mutex<>> Creating Aliasing Semantics**

**Location**: `src/collections.rs`, all three types

```rust
pub struct ArrayList<T> {
    data: Arc<Mutex<Vec<T>>>,
}

impl<T: Clone> Clone for ArrayList<T> {
    fn clone(&self) -> Self {
        Self {
            data: Arc::clone(&self.data),
        }
    }
}
```

**The Problem**: Cloning an `ArrayList` doesn't copy the underlying data — it **aliases the same Mutex<Vec<T>>** between two ArrayList handles. This is **value semantics by name, aliasing semantics by behavior**.

```rust
let list1 = ArrayList::new();
list1.add(10)?;

let list2 = list1.clone();  // User thinks this copies the list
list2.add(20)?;

let val = list1.get(1)?;  // But list1 and list2 share the same underlying data!
assert_eq!(val, 20);  // Surprise — they're the same list
```

This is **neither documented nor obvious**. Users expect `clone()` to produce an independent copy.

**Fix**: Either:

1. **Remove Clone** and force explicit shared ownership (e.g., `Arc<ArrayList>`)
2. **Implement value Clone** that actually copies the data:

```rust
impl<T: Clone> Clone for ArrayList<T> {
    fn clone(&self) -> Self {
        let data = self.data.lock().unwrap();
        let copy = data.clone();
        Self {
            data: Arc::new(Mutex::new(copy)),
        }
    }
}
```

Option 2 is recommended (value semantics).

---

### **STD-012: FFI exit() Shadows C stdlib exit (Symbol Conflict)**

**Location**: `src/ffi.rs`, lines 13–16

```rust
#[no_mangle]
pub extern "C" fn exit(code: i32) -> ! {
    std::process::exit(code)
}
```

**The Problem**:

This symbol has the same name as the C standard library's `exit()`. In a staticlib, this can **silently override** the C stdlib's function when the library is linked into a C program.

If a C program does:

```c
#include <stdlib.h>
exit(1);  // Which exit() does this call?
```

With the Axle staticlib linked, it will call Axle's version, not libc's. This breaks C code that depends on the standard `exit()` behavior.

**Fix**: Use the established pattern from the rest of the codebase:

```rust
#[no_mangle]
pub extern "C" fn __axle_exit(code: i32) -> ! {
    std::process::exit(code)
}
```

And update `axle_codegen/src/runtime.rs` to call `__axle_exit` instead of `exit`.

---

### **STD-013: ThreadPoolExecutor Ignores Pool Size Parameters**

**Location**: `src/concurrent.rs`, lines 181–211

```rust
pub struct ThreadPoolExecutor {
    core_threads: usize,
    max_threads: usize,
    // But the actual spawning ignores both
}

impl ThreadPoolExecutor {
    pub fn execute(&self, task: Box<dyn FnOnce() + Send + 'static>) {
        thread::spawn(move || task());  // Unbounded spawning
    }
}
```

The constructor accepts `core_threads` and `max_threads` but **never uses them**. Every task spawns a new thread unconditionally. This is **not a thread pool**, it's a **thread spawner**.

**Impact**: Code that does:

```rust
let pool = ThreadPoolExecutor::new(4, 8);  // Expect at most 8 threads
for item in items.iter() {
    pool.execute(Box::new(|| process(item)));  // Spawns unbounded threads
}
```

Will create one thread per item, potentially exhausting system resources.

**Fix**: Either rename to `ThreadSpawner` and document the unbounded behavior, or implement a real bounded pool:

```rust
pub fn execute(&self, task: Box<dyn FnOnce() + Send + 'static>) {
    self.queue.send(task)
        .map_err(|_| AxleError::Threading("queue closed"))?;
}
```

Using a bounded queue (mpsc with a limited capacity or crossbeam::channel with a bounded buffer).

---

### **STD-014: Socket::new Stores Invalid State**

**Location**: `src/net.rs`, lines 24–44

The constructor calls `TcpStream::connect()` but stores the stream:

```rust
pub struct Socket {
    stream: Arc<Mutex<TcpStream>>,
    connected: bool,  // Lies about the actual state
}
```

But the `connected` flag is manually managed and can be **out of sync** with the actual connection state. If the TCP connection is reset by the server, `connected` still says `true`.

---

### **STD-015: STDLIB_VERSION Duplicates Cargo.toml Version**

**Location**: `src/lib.rs`, line 20

```rust
pub const STDLIB_VERSION: &str = "0.1.0";
```

This duplicates the `version` field in `Cargo.toml`. It will inevitably **diverge** when the version is bumped.

**Fix**: Use the environment variable:

```rust
pub const STDLIB_VERSION: &str = env!("CARGO_PKG_VERSION");
```

---

## VACUOUS TESTS (False Confidence)

### **STD-014: test_socket_fields Doesn't Touch Socket Code**

**Location**: `src/net.rs`, lines 193–201

```rust
#[test]
fn test_socket_fields() {
    let host = "127.0.0.1".to_string();
    let port = 8080u16;
    assert_eq!(host, host);
    assert_eq!(port, port);
}
```

This test was written to **avoid triggering the panic in Socket::new()** (STD-001). It asserts trivial string/number equalities and **never constructs a Socket**. This is the same **vacuous test anti-pattern** as in codegen.

Once STD-001 is fixed (Socket::new returns AxleResult), this must be replaced with:

```rust
#[test]
fn test_socket_new() {
    // Test that new() succeeds without connecting
    let socket = Socket::new("127.0.0.1", 9999)
        .expect("Socket::new should not fail");
    assert_eq!(socket.connected(), false);
}

#[tokio::test]
async fn test_socket_connect_fails_gracefully() {
    let mut socket = Socket::new("127.0.0.1", 1)
        .expect("Socket::new should not fail");
    
    let result = socket.connect().await;
    assert!(result.is_err());  // Port 1 is not open
}
```

---

## Refactoring Priority Matrix

| Issue | Severity | Effort | Blocker |
|-------|----------|--------|---------|
| STD-001: Socket::new panic | **CRITICAL** | 30 min | Blocks net.rs |
| STD-002: .lock().unwrap() on collections | **CRITICAL** | 1.5 hour | Blocks all collection use |
| STD-010: Socket::close doesn't close | **CRITICAL** | 20 min | Blocks net.rs |
| STD-008: printf ignores args | **HIGH** | 30 min | Blocks io.rs |
| STD-006: AtomicInteger → atomic | **HIGH** | 30 min | Blocks concurrent.rs |
| STD-003: Remove staticlib from workspace crate | **HIGH** | 10 min | Simplifies build |
| STD-005: Pick sync or async HTTP | **HIGH** | 1 hour | Blocks net.rs |
| STD-004: Remove tokio dependency | **HIGH** | 5 min | Reduces bloat |
| STD-007: Implement thiserror | **MEDIUM** | 20 min | Improves errors |
| STD-009: Fix file open dead code | **MEDIUM** | 20 min | Blocks io.rs |
| STD-011: Document aliasing semantics | **MEDIUM** | 30 min | Blocks collections clarity |
| STD-012: Rename exit → __axle_exit | **MEDIUM** | 10 min | Blocks ffi.rs |
| STD-013: Rename ThreadPoolExecutor or implement pool | **MEDIUM** | 45 min | Blocks concurrent.rs |
| STD-014: Replace vacuous test | **LOW** | 20 min | Test coverage |
| STD-015: Use env! for version | **LOW** | 5 min | Version management |

**Total Effort**: ~6 hours for all fixes

---

## Recommended Action Plan

### Phase 1 (2 hours) — Correctness & Safety
1. Fix STD-001 (Socket::new returns AxleResult)
2. Fix STD-002 (collections propagate lock errors)
3. Fix STD-010 (Socket::close actually closes)

### Phase 2 (1.5 hours) — Functionality
4. Fix STD-008 (printf formatting)
5. Fix STD-009 (file handle lifecycle)
6. Fix STD-005 (choose sync or async HTTP)

### Phase 3 (1.5 hours) — Architecture & Performance
7. Fix STD-003 (remove staticlib from workspace crate)
8. Fix STD-004 (remove unused tokio)
9. Fix STD-006 (use real atomics)
10. Fix STD-012 (rename exit symbol)

### Phase 4 (30 min) — Polish
11. Fix STD-007 (thiserror)
12. Fix STD-013 (ThreadPoolExecutor)
13. Fix STD-014 & STD-015 (tests and version)

---

## Blocking Status

**This crate blocks**:
- Any integration tests that use network, I/O, or concurrency
- Building Axle programs that use stdlib features
- Production use of any stdlib component

**Estimated timeline to production-ready**: 6–8 hours of focused refactoring

---

**Generated by**: @coherence architectural audit  
**Next step**: Fix Phase 1 issues immediately, then proceed to integration
