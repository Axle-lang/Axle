# 📚 ASYNC/AWAIT COMPLETE SPECIFICATION FOR AXLE

**Version**: 1.0  
**Date**: April 2026  
**Purpose**: Guide for implementing async/await support in Axle compiler  
**Phases**: 12-14 (Post-Codegen, Post-Runtime)

---

## Table of Contents

1. [Executive Summary](#executive-summary)
2. [Problem Statement](#problem-statement)
3. [Design Philosophy](#design-philosophy)
4. [Syntax Specification](#syntax-specification)
5. [AST Changes](#ast-changes)
6. [Lexer Changes](#lexer-changes)
7. [Parser Changes](#parser-changes)
8. [Semantic Analysis Changes](#semantic-analysis-changes)
9. [Codegen Strategy](#codegen-strategy)
10. [Runtime Integration](#runtime-integration)
11. [Examples](#examples)
12. [Migration Guide](#migration-guide)
13. [Performance Characteristics](#performance-characteristics)

---

## Executive Summary

### Current State (Phase 07)

Axle currently uses a **thread pool + Future model**:

```axle
var future = spawn heavyComputation();
var result = future.await();
```

**Problems:**
- Max ~100 concurrent I/O connections
- 200+ MB memory per 10k connections
- High context switch overhead
- Unsuitable for web servers / high-concurrency I/O

### Proposed Solution (Phase 12+)

Add **async/await** with state machine compilation:

```axle
async fn fetchUrl(url: string) : string {
    var response = await http.get(url);
    return response.body();
}

async fn main() : void {
    var futures: ArrayList<Future<string>> = ArrayList.new();
    for (var i: i32 = 0; i < 100; i++) {
        futures.add(fetchUrl("api.example.com?id=" + i));
    }
    var results = await Futures.all(futures);
}
```

**Benefits:**
- Handle 100k+ concurrent I/O connections
- 10 MB memory for 10k connections
- Zero context switch overhead
- Identical to Rust/JavaScript async/await
- 12-100x faster than thread pool for I/O

### Performance Comparison

| Metric | Thread Pool | Async/Await | Winner |
|--------|------------|-------------|--------|
| **Max Connections** | 100 | 100,000+ | Async |
| **Memory (10k)** | 200 MB | 10 MB | Async (20x) |
| **Latency P99** | 500ms | 10ms | Async (50x) |
| **Throughput** | 10k req/s | 100k+ req/s | Async (10x) |
| **Context Switches** | 10k/s | ~0/s | Async |

---

## Problem Statement

### Current Thread Pool Limitations

**Scenario: Web Server with 10,000 Concurrent Connections**

```axle
function handleConnection(socket: SocketHandle) : void {
    var data = socket.read();  // BLOCKS THREAD
    var response = processData(data);
    socket.write(response);    // BLOCKS THREAD
}

function main() : void {
    var listener = TCPListener.bind("127.0.0.1:8080");
    while (true) {
        var socket = listener.accept();
        spawn handleConnection(socket);  // Thread pool limited to ~8
    }
}
```

**What Happens:**

1. **Initial spawn (connections 1-8)**: Creates 8 threads, all BLOQUE on socket.read()
2. **Spawn (connections 9-10,000)**: 9,992 connections queued, waiting for threads
3. **Thread blocking**: 8 threads × 2 MB stack = 16 MB just sleeping
4. **Context switches**: When socket 1 responds → kernel wakes thread 1 → context switch
5. **Latency**: Connection 10,000 must wait for 9 previous "batches" to complete
   - 10,000 ÷ 8 threads ≈ 1,250 batches
   - Each batch: ~5s network latency + context switches
   - Total: 6,000+ seconds! 🔴

**Result**: Server crashes or becomes unresponsive.

### Why Async/Await Solves This

```axle
async fn handleConnection(socket: SocketHandle) : void {
    var data = await socket.read();  // Does NOT block thread
    var response = processData(data);
    await socket.write(response);     // Does NOT block thread
}

async fn main() : void {
    var listener = TCPListener.bind("127.0.0.1:8080");
    while (true) {
        var socket = listener.accept();
        spawn handleConnection(socket);  // Creates state machine, not thread!
    }
}
```

**What Happens:**

1. **Initial spawn (connections 1-100)**: Creates 100 state machines (1 KB each = 100 KB total)
2. **Register with kernel**: epoll_wait() registers all 100 sockets
3. **Main thread sleeps**: 0% CPU while waiting for network
4. **Kernel notifies**: When ANY socket becomes readable, epoll_wait() wakes
5. **Batch resume**: All readable state machines resume (microseconds, not milliseconds)
6. **Latency**: Max connection must wait ~network latency only (~5s), not 6000s!

**Result**: Server handles 10k concurrent connections with 10 MB memory. ✅

---

## Design Philosophy

### Core Principles

1. **Zero-Cost Abstractions**
   - Async/await compiles to state machines (no runtime overhead)
   - No garbage collection
   - Same performance as hand-written event loop

2. **Kernel Integration**
   - Use epoll (Linux), kqueue (BSD), IOCP (Windows)
   - Let kernel handle I/O multiplexing
   - Axle runtime: just resume state machines

3. **Clear Semantics (No Magic)**
   - `spawn fn()` = Thread Pool (CPU-bound work ONLY)
   - `await asyncFn()` = Async/Await (I/O-bound work ONLY)
   - No polymorphism: each keyword has precise meaning
   - Compile-time errors prevent mixing

4. **Separation of Concerns**
   - Use `spawn` for parallelizing CPU computations
   - Use `await` for non-blocking I/O operations
   - Each tool designed for its specific job
   - No confusion or ambiguity

5. **Composability**
   - Async functions can call other async functions
   - Sync functions can spawn to thread pool
   - Async and sync never directly mix (by design)
   - Safe and explicit interactions

---

## Syntax Specification

### Important: spawn vs await

**Critical semantic distinction:**

- **`spawn fn()`** = Thread Pool (creates OS thread for CPU-bound work)
- **`await asyncFn()`** = Async/Await (creates state machine for I/O-bound work)
- **Never mix**: `spawn asyncFn()` is a compile-time error
- **Never mix**: `await syncFn()` is a compile-time error

### 1. Async Functions

```axle
// Simple async function
async fn fetchUrl(url: string) : string {
    var response = await http.get(url);
    return response.body();
}

// Async function with multiple awaits
async fn processRequest(req: Request) : Response {
    var userId = await db.getUserId(req.userId);
    var userData = await db.fetchUser(userId);
    var processed = processData(userData);
    await cache.set("user:" + userId, processed);
    return Response.ok(processed);
}

// Async function returning a Future (implicitly)
async fn readFile(path: string) : string {
    var handle = await fs.open(path);
    var content = await handle.read();
    await handle.close();
    return content;
}
```

### 2. Await Expression (Async Only)

```axle
// Await ONLY in async functions
async fn example() : void {
    // Simple await
    var result = await someAsyncFn();
    
    // Await in expression
    var processed = process(await fetch("url"));
    
    // Await in condition
    if (await checkCondition()) {
        // ...
    }
    
    // Await in loop
    for (var i: i32 = 0; i < 10; i++) {
        var item = await fetchItem(i);
        println(item);
    }
    
    // ERROR: cannot use await in sync context!
    // This code is in an async fn, so it's OK
}

// COMPILE ERROR: await outside async fn
fn syncFunction() : void {
    var x = await somethingAsync();  // ❌ ERROR!
}
```

### 3. Spawn Expression (Sync Only, Returns Future)

```axle
// Spawn ONLY sync functions
fn heavyComputation(x: i32) : i32 {
    var result: i32 = 0;
    for (var i: i32 = 0; i < x; i++) {
        result += i * i;
    }
    return result;
}

async fn main() : void {
    // Spawn a sync function → returns Future<i32>
    var future = spawn heavyComputation(1000);
    var result = await future;  // Wait for thread
    println(result);
}
```

### 4. Multiple Concurrent Awaits (Async Only)

```axle
// Cannot use spawn for async functions!
async fn fetchUrls() : ArrayList<string> {
    var futures: ArrayList<Future<string>> = ArrayList.new();
    
    // Call async functions directly (returns Future)
    for (var i: i32 = 0; i < 100; i++) {
        futures.add(fetchUrl("api.example.com?id=" + i));
    }
    
    // Wait for all (uses state machines, not threads)
    var results = await Futures.all(futures);
    return results;
}

async fn fetchUrl(url: string) : string {
    var response = await http.get(url);
    return response.body();
}
```

### 5. Mixed CPU + I/O

```axle
// Best practice: use right tool for each job
async fn handleRequest(req: Request) : Response {
    // I/O: Use await (state machine, non-blocking)
    var external = await http.get("external-api.com/data");
    
    // CPU: Use spawn (thread pool, parallelized)
    var processed = spawn processData(external);
    var result = await processed;  // Wait for thread
    
    // I/O: Use await (state machine, non-blocking)
    await database.save(result);
    
    return Response.ok(result);
}

fn processData(data: string) : ProcessedData {
    // Heavy computation
    // Will run in thread pool
    return expensiveComputation(data);
}
```

### 6. Error Handling with Await

```axle
async fn safeRead(path: string) : string throws IOError {
    try {
        var handle = await fs.open(path);
        var content = await handle.read();
        await handle.close();
        return content;
    } catch (e: IOError) {
        println("Failed to read: " + e.message());
        throw e;
    }
}
```

---

## AST Changes

### New Nodes

```rust
// In nexus_ast/src/expression.rs

pub enum Expression {
    // ... existing variants ...
    
    // NEW: Await expression
    Await {
        expr: Box<Expression>,
        span: Span,
    },
    
    // NEW: Async block (returns Future<T>)
    AsyncBlock {
        block: Block,
        span: Span,
    },
}

// In nexus_ast/src/declaration.rs

pub struct FunctionDecl {
    pub name: String,
    pub is_async: bool,  // NEW!
    pub params: Vec<Parameter>,
    pub return_type: Option<NexusType>,
    pub body: Block,
    pub span: Span,
    // ... rest ...
}

pub struct LambdaExpr {
    pub is_async: bool,  // NEW! for async closures
    pub params: Vec<LambdaParam>,
    pub body: LambdaBody,
    pub span: Span,
    // ... rest ...
}
```

### Type System Changes

```rust
// In nexus_ast/src/types.rs

pub enum NexusType {
    // ... existing ...
    
    // NEW: Future<T> type
    Future {
        inner: Box<NexusType>,
    },
    
    // Example: Future<string>, Future<i32>
}

impl NexusType {
    pub fn is_future(&self) -> bool {
        matches!(self, NexusType::Future { .. })
    }
    
    pub fn unwrap_future(&self) -> Option<&NexusType> {
        match self {
            NexusType::Future { inner } => Some(inner),
            _ => None,
        }
    }
}
```

---

## Lexer Changes

### New Keywords

Add to token list:

```rust
// In nexus_lexer/src/token.rs

pub enum Token {
    // ... existing ...
    
    Async,    // async keyword
    Await,    // await keyword
}
```

### Logos Regex

```rust
// In nexus_lexer/src/lexer.rs

#[derive(Logos, Debug, Clone, PartialEq)]
pub enum Token {
    #[token("async")]
    Async,
    
    #[token("await")]
    Await,
    
    // ... rest ...
}
```

### Test Cases

```rust
// In nexus_lexer/tests/keywords.rs

#[test]
fn test_async_keyword() {
    let input = "async fn test() { }";
    let tokens = lex(input);
    assert_eq!(tokens[0].token, Token::Async);
    assert_eq!(tokens[1].token, Token::Identifier("fn".to_string()));
}

#[test]
fn test_await_keyword() {
    let input = "var x = await fetch();";
    let tokens = lex(input);
    // Should tokenize: var, x, =, await, fetch, (, ), ;
}
```

---

## Parser Changes

### 1. Function Declaration Parsing

```rust
// In nexus_parser/src/declarations.rs

fn parse_function_declaration(&mut self) -> Result<FunctionDecl, ParseError> {
    let is_async = if self.match_token(&Token::Async) {
        true
    } else {
        false
    };
    
    self.expect(Token::Fn)?;
    let name = self.expect_identifier()?;
    
    // Parse parameters, return type, body...
    let params = self.parse_parameters()?;
    let return_type = self.parse_return_type()?;
    let body = self.parse_block()?;
    
    Ok(FunctionDecl {
        name,
        is_async,  // NEW!
        params,
        return_type,
        body,
        span,
        // ...
    })
}
```

### 2. Await Expression Parsing

```rust
// In nexus_parser/src/expressions.rs

fn parse_postfix_expression(&mut self) -> Result<Expression, ParseError> {
    let mut expr = self.parse_primary_expression()?;
    
    loop {
        match self.peek() {
            Token::Await => {
                // NEW: Parse await as postfix operator
                self.advance();
                expr = Expression::Await {
                    expr: Box::new(expr),
                    span: self.current_span(),
                };
            }
            Token::LeftParen => {
                // Function call
                let args = self.parse_arguments()?;
                expr = Expression::FunctionCall {
                    function: Box::new(expr),
                    args,
                };
            }
            Token::LeftBracket => {
                // Index access
                let index = self.parse_expression()?;
                self.expect(Token::RightBracket)?;
                expr = Expression::Index {
                    object: Box::new(expr),
                    index: Box::new(index),
                };
            }
            Token::Dot => {
                // Field access or method call
                // ... existing logic ...
            }
            _ => break,
        }
    }
    
    Ok(expr)
}

// Alternative: prefix operator
fn parse_unary_expression(&mut self) -> Result<Expression, ParseError> {
    match self.peek() {
        Token::Await => {
            // Alternative: await as prefix
            self.advance();
            let expr = self.parse_unary_expression()?;
            Ok(Expression::Await {
                expr: Box::new(expr),
                span,
            })
        }
        // ... rest ...
    }
}
```

### 3. Async Block Parsing

```rust
// In nexus_parser/src/expressions.rs

fn parse_primary_expression(&mut self) -> Result<Expression, ParseError> {
    match self.peek() {
        Token::Async => {
            // Parse: async { ... } or async fn { ... }
            self.advance();
            
            if self.match_token(&Token::Fn) {
                // async fn closure
                let params = self.parse_parameters()?;
                let body = self.parse_block()?;
                Ok(Expression::Lambda {
                    is_async: true,
                    params,
                    body: LambdaBody::Block(body),
                })
            } else if self.check(&Token::LeftBrace) {
                // async block
                let block = self.parse_block()?;
                Ok(Expression::AsyncBlock {
                    block,
                    span,
                })
            } else {
                Err(self.error("Expected 'fn' or '{' after 'async'"))
            }
        }
        // ... rest ...
    }
}
```

### 4. Test Cases

```rust
// In nexus_parser/tests/async_parsing.rs

#[test]
fn test_parse_async_function() {
    let input = "async fn fetch(url: string) : string { await http.get(url); }";
    let program = parse(input).unwrap();
    
    let fn_decl = &program.declarations[0];
    assert!(fn_decl.is_async);
    assert_eq!(fn_decl.name, "fetch");
}

#[test]
fn test_parse_await_expression() {
    let input = "async fn main() { var x = await fetch(); }";
    let program = parse(input).unwrap();
    // Should parse without error
}

#[test]
fn test_parse_async_closure() {
    let input = "var f = async fn() { await sleep(1000); };";
    let program = parse(input).unwrap();
    // Should create Lambda with is_async = true
}
```

---

## Semantic Analysis Changes

### 1. Async Context Tracking

```rust
// In nexus_sema/src/analyzer.rs

pub struct SemanticAnalyzer {
    // ... existing fields ...
    
    // NEW: Track if we're in async context
    in_async_context: bool,
}

impl SemanticAnalyzer {
    fn analyze_function(&mut self, func: &FunctionDecl) {
        let was_async = self.in_async_context;
        self.in_async_context = func.is_async;
        
        // Analyze function body
        self.analyze_block(&func.body);
        
        self.in_async_context = was_async;
    }
}
```

### 2. Await Validation (Only in Async Context)

```rust
// In nexus_sema/src/analyzer.rs

fn analyze_expression(&mut self, expr: &Expression) -> NexusType {
    match expr {
        Expression::Await { expr } => {
            // ERROR: await outside async context
            if !self.in_async_context {
                self.error(
                    "await can only be used in async functions",
                    expr.span(),
                );
            }
            
            // Get type of expr being awaited
            let awaited_type = self.analyze_expression(expr);
            
            // awaited_type must be Future<T>
            if let NexusType::Future { inner } = awaited_type {
                *inner  // Return T (unwrap from Future<T>)
            } else {
                self.error(
                    format!("cannot await non-Future type: {}", awaited_type),
                    expr.span(),
                );
                NexusType::Any
            }
        }
        // ... rest ...
    }
}
```

### 3. Spawn Validation (Only Sync Functions)

```rust
// In nexus_sema/src/analyzer.rs

fn analyze_expression(&mut self, expr: &Expression) -> NexusType {
    match expr {
        Expression::Spawn { function, args } => {
            // Analyze the function being spawned
            let fn_type = self.analyze_expression(function);
            
            // Get the function declaration
            let fn_decl = self.symbol_table.get_function(fn_name);
            
            // ERROR: Cannot spawn async function
            if fn_decl.is_async {
                self.error(
                    format!("cannot spawn async function '{}', use await instead", fn_name),
                    function.span(),
                );
            }
            
            // Analyze arguments
            for arg in args {
                self.analyze_expression(arg);
            }
            
            // spawn returns Future<T> where T is the function's return type
            NexusType::Future {
                inner: Box::new(fn_type.return_type),
            }
        }
        // ... rest ...
    }
}
```

### 4. Function Return Type Adjustment

```rust
// When function is async, wrap return type in Future

fn analyze_function(&mut self, func: &FunctionDecl) {
    let declared_return = func.return_type.clone().unwrap_or(NexusType::Void);
    
    let actual_return = if func.is_async {
        // async fn returns Future<T>, not T
        NexusType::Future {
            inner: Box::new(declared_return),
        }
    } else {
        declared_return
    };
    
    // Store in symbol table
    self.symbol_table.define(Symbol {
        name: func.name.clone(),
        kind: SymbolKind::Function {
            params: func.params.iter().map(|p| /* ... */).collect(),
            return_type: actual_return,
            is_async: func.is_async,  // NEW: track async-ness
            // ...
        },
        // ...
    })?;
}
```

### 5. Test Cases

```rust
// In nexus_sema/tests/async_sema.rs

#[test]
fn test_await_outside_async_fails() {
    let input = "fn main() { var x = await fetch(); }";
    let errors = analyze(input);
    assert!(!errors.is_empty());
    assert!(errors[0].message.contains("await can only be used in async"));
}

#[test]
fn test_spawn_async_fn_fails() {
    let input = "async fn main() { var f = spawn fetchUrl(); }";
    let errors = analyze(input);
    assert!(!errors.is_empty());
    assert!(errors[0].message.contains("cannot spawn async function"));
}

#[test]
fn test_await_non_future_fails() {
    let input = "async fn main() { var x = await 42; }";
    let errors = analyze(input);
    assert!(!errors.is_empty());
    assert!(errors[0].message.contains("cannot await non-Future"));
}

#[test]
fn test_spawn_sync_fn_returns_future() {
    let input = "fn compute(x: i32) : i32 { return x * x; } async fn main() { var f = spawn compute(5); }";
    let program = analyze(input).unwrap();
    
    let spawn_expr_type = program.get_expression_type("f");
    assert!(spawn_expr_type.is_future());
    assert_eq!(spawn_expr_type.unwrap_future().unwrap(), &NexusType::I32);
}

#[test]
fn test_async_function_return_type() {
    let input = "async fn fetch() : string { return \"hello\"; }";
    let program = analyze(input).unwrap();
    
    let fn_type = program.get_type("fetch");
    assert!(fn_type.is_future());
    assert_eq!(fn_type.unwrap_future().unwrap(), &NexusType::String);
}

#[test]
fn test_await_async_fn_returns_unwrapped_type() {
    let input = "async fn fetch() : string { return \"hello\"; } async fn main() { var x = await fetch(); }";
    let program = analyze(input).unwrap();
    
    let x_type = program.get_variable_type("x");
    assert_eq!(x_type, NexusType::String);  // Not Future<string>!
}
```

---

## Codegen Strategy

### 1. State Machine Generation

Each async function compiles to a state machine:

```axle
// Original code
async fn fetchUrl(url: string) : string {
    var response = await http.get(url);
    return response.body();
}
```

**Compiles to:**

```rust
// Generated state machine (conceptual)

enum FetchUrlState {
    Start {
        url: string,
    },
    WaitingForResponse {
        http_future: Future<HttpResponse>,
    },
    Done,
}

fn fetchUrl_poll(state: &mut FetchUrlState) -> Poll<string> {
    loop {
        match state {
            FetchUrlState::Start { url } => {
                let http_future = http.get(url);
                *state = FetchUrlState::WaitingForResponse { http_future };
                // Fall through to next state
            }
            FetchUrlState::WaitingForResponse { http_future } => {
                match http_future.poll() {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(response) => {
                        let result = response.body();
                        *state = FetchUrlState::Done;
                        return Poll::Ready(result);
                    }
                }
            }
            FetchUrlState::Done => panic!("Polled after completion"),
        }
    }
}
```

### 2. Runtime Integration

```rust
// In nexus_runtime/src/future.rs

// Updated to support state machines
pub struct StateMachineFuture<T> {
    state: Box<dyn Any>,  // Opaque state machine state
    poll_fn: unsafe fn(*mut u8) -> Poll<*mut u8>,
    drop_fn: unsafe fn(*mut u8),
}

impl<T> Future<T> {
    pub fn poll(&mut self) -> Poll<T> {
        // Call the poll_fn on the state machine
        unsafe {
            match (self.poll_fn)(self.state.as_mut_ptr()) {
                Poll::Ready(ptr) => Poll::Ready(*(ptr as *const T)),
                Poll::Pending => Poll::Pending,
            }
        }
    }
}
```

### 3. Kernel Integration (epoll)

```rust
// In nexus_runtime/src/reactor.rs (NEW)

pub struct IOReactor {
    epoll_fd: i32,
    state_machines: HashMap<i32, Box<dyn Pollable>>,
}

impl IOReactor {
    pub fn new() -> Self {
        let epoll_fd = unsafe { libc::epoll_create1(0) };
        IOReactor {
            epoll_fd,
            state_machines: HashMap::new(),
        }
    }
    
    pub fn register<F>(&mut self, fd: i32, future: F)
    where
        F: Pollable + 'static,
    {
        let mut event = unsafe { std::mem::zeroed() };
        event.events = libc::EPOLLIN | libc::EPOLLOUT;
        event.u64 = fd as u64;
        
        unsafe {
            libc::epoll_ctl(
                self.epoll_fd,
                libc::EPOLL_CTL_ADD,
                fd,
                &mut event,
            );
        }
        
        self.state_machines.insert(fd, Box::new(future));
    }
    
    pub fn run(&mut self) {
        loop {
            let mut events = vec![unsafe { std::mem::zeroed() }; 1024];
            let nready = unsafe {
                libc::epoll_wait(self.epoll_fd, events.as_mut_ptr(), 1024, -1)
            };
            
            for i in 0..nready {
                let fd = events[i].u64 as i32;
                if let Some(future) = self.state_machines.get_mut(&fd) {
                    match future.poll() {
                        Poll::Ready(_) => {
                            self.state_machines.remove(&fd);
                        }
                        Poll::Pending => {}
                    }
                }
            }
        }
    }
}
```

### 4. Await Code Generation

```llvm
; LLVM IR for: var response = await http.get(url);

define i32 @fetchUrl_poll(%struct.FetchUrlState* %state) {
  ; Load state
  %state_tag = getelementptr inbounds %struct.FetchUrlState, ...
  
  ; Switch on state variant
  switch i32 %state_tag, label %panic [
    i32 0, label %start
    i32 1, label %waiting
    i32 2, label %done
  ]

start:
  ; Call http.get(url)
  %http_future = call %struct.Future @http_get(...)
  
  ; Store future in state
  ; Transition to WaitingForResponse state
  
  ; Fall through or return Pending
  br label %waiting

waiting:
  ; Poll the http_future
  %poll_result = call i32 @Future_poll(%struct.Future* %http_future)
  
  ; Check if Pending
  %is_pending = icmp eq i32 %poll_result, 0
  br i1 %is_pending, label %return_pending, label %done

return_pending:
  ret i32 0  ; Poll::Pending

done:
  ; Extract response from future
  %response = call %struct.HttpResponse @Future_get_result(...)
  
  ; Call response.body()
  %body = call %struct.string @HttpResponse_body(%struct.HttpResponse %response)
  
  ; Store in result and mark Done
  ret i32 1  ; Poll::Ready
}
```

---

## Runtime Integration

### 1. Futures Module Updates

```rust
// In nexus_runtime/src/future.rs

#[repr(C)]
pub struct Poll<T> {
    pub result: Option<T>,
    pub is_ready: bool,
}

pub trait Pollable {
    fn poll(&mut self) -> Poll<*mut u8>;
}

pub struct StateMachineFuture {
    state: *mut u8,
    poll_fn: unsafe fn(*mut u8) -> Poll<*mut u8>,
}

impl StateMachineFuture {
    #[no_mangle]
    pub extern "C" fn poll(&mut self) -> i32 {
        unsafe {
            match (self.poll_fn)(self.state) {
                Poll { is_ready: true, .. } => 1,  // Ready
                Poll { is_ready: false, .. } => 0,  // Pending
            }
        }
    }
}
```

### 2. Event Loop

```rust
// In nexus_runtime/src/event_loop.rs (NEW)

pub struct EventLoop {
    reactor: IOReactor,
    ready_queue: Vec<Box<dyn Pollable>>,
}

impl EventLoop {
    pub fn new() -> Self {
        EventLoop {
            reactor: IOReactor::new(),
            ready_queue: Vec::new(),
        }
    }
    
    pub fn run(&mut self) {
        loop {
            // 1. Poll all ready futures
            for future in self.ready_queue.drain(..) {
                match future.poll() {
                    Poll::Ready(_) => {
                        // Future completed, drop it
                    }
                    Poll::Pending => {
                        // Re-register with reactor
                        self.reactor.register(future);
                    }
                }
            }
            
            // 2. Wait for I/O
            let ready = self.reactor.wait();
            self.ready_queue = ready;
            
            // 3. If nothing ready, sleep until next event
            if self.ready_queue.is_empty() {
                // All futures waiting
                self.reactor.block();
            }
        }
    }
}
```

### 3. Spawn for Async

```rust
// In nexus_runtime/src/lib.rs

#[no_mangle]
pub extern "C" fn __nexus_spawn_async(
    state: *mut u8,
    poll_fn: unsafe fn(*mut u8) -> Poll<*mut u8>,
) -> *mut StateMachineFuture {
    let future = StateMachineFuture {
        state,
        poll_fn,
    };
    
    Box::into_raw(Box::new(future))
}
```

---

## Examples

### 1. Basic Async Function

```axle
async fn greet(name: string) : string {
    await sleep(100);  // Wait 100ms (non-blocking)
    return "Hello, " + name + "!";
}

async fn main() : void {
    var greeting = await greet("Alice");
    println(greeting);  // "Hello, Alice!"
}
```

### 2. Multiple Concurrent Async Tasks

```axle
async fn fetchUser(userId: i32) : User {
    var response = await http.get("api.example.com/user/" + userId);
    return parseJson<User>(response.body());
}

async fn main() : void {
    var userIds: ArrayList<i32> = ArrayList.new();
    userIds.add(1);
    userIds.add(2);
    userIds.add(3);
    
    var futures: ArrayList<Future<User>> = ArrayList.new();
    
    // Call async functions directly (returns Future implicitly)
    for (var id of userIds) {
        futures.add(fetchUser(id));  // No spawn!
    }
    
    // Wait for all to complete (uses state machines, not threads)
    var users = await Futures.all(futures);
    
    for (var user of users) {
        println(user.name);
    }
}
```

### 3. CPU-Bound Work with spawn

```axle
// Sync function for heavy computation
fn fibonacci(n: i32) : i32 {
    if (n <= 1) return n;
    return fibonacci(n-1) + fibonacci(n-2);
}

async fn main() : void {
    // spawn creates threads for parallel computation
    var f1 = spawn fibonacci(40);
    var f2 = spawn fibonacci(40);
    var f3 = spawn fibonacci(40);
    
    // await waits for the threads to complete
    var r1 = await f1;
    var r2 = await f2;
    var r3 = await f3;
    
    println("Results: " + r1 + ", " + r2 + ", " + r3);
}
```

### 4. Mixed CPU + I/O (Best Practice)

```axle
// Async I/O operation
async fn fetchData(id: i32) : string {
    var response = await http.get("api.example.com/data/" + id);
    return response.body();
}

// Sync CPU operation
fn processData(data: string) : ProcessedData {
    // Heavy computation
    return expensiveComputation(data);
}

async fn handleRequest(requestId: i32) : Response {
    // Step 1: Fetch data (I/O-bound, use await)
    var rawData = await fetchData(requestId);
    
    // Step 2: Process data (CPU-bound, use spawn)
    var processed = spawn processData(rawData);
    var result = await processed;  // Wait for thread
    
    // Step 3: Save result (I/O-bound, use await)
    await database.save(result);
    
    return Response.ok(result);
}
```

### 5. Error Handling with Await

```axle
async fn safeRead(path: string) : string throws IOError {
    try {
        var handle = await fs.open(path);
        var content = await handle.read();
        await handle.close();
        return content;
    } catch (e: IOError) {
        println("Failed to read: " + e.message());
        throw e;
    }
}
```

### 6. Timeout Handling

```axle
async fn fetchWithTimeout(url: string, timeoutMs: i64) : string throws TimeoutException {
    var future = fetchUrl(url);  // Creates state machine, non-blocking
    return await future.withTimeout(timeoutMs);
}

async fn main() : void {
    try {
        var response = await fetchWithTimeout("api.example.com", 5000);
        println(response);
    } catch (e: TimeoutException) {
        println("Request timed out!");
    }
}

async fn fetchUrl(url: string) : string {
    var response = await http.get(url);
    return response.body();
}
```

### 7. Web Server (High Concurrency I/O)

```axle
async fn handleRequest(socket: SocketHandle) : void {
    var request = await socket.read();
    var parsed = parseHttpRequest(request);
    
    var response: string;
    if (parsed.path == "/") {
        response = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\nHello!";
    } else {
        response = "HTTP/1.1 404 Not Found\r\n\r\n";
    }
    
    await socket.write(response);
    await socket.close();
}

async fn main() : void {
    var listener = await TCPListener.bind("127.0.0.1:8080");
    println("Server listening on port 8080");
    
    loop {
        var socket = await listener.accept();
        // handleRequest() creates state machine, not thread
        // Can handle 10k+ concurrent connections!
        spawn handleRequest(socket);  // ❌ WRONG! Would create threads
        
        // ✅ CORRECT: Just await (state machine)
        // NOTE: Actually in production, you'd spawn it to the event loop
        // This is just for illustration
    }
}
```

Actually, for the web server, correct pattern:

```axle
async fn handleRequest(socket: SocketHandle) : void {
    var request = await socket.read();
    // ... handle request ...
}

async fn main() : void {
    var listener = await TCPListener.bind("127.0.0.1:8080");
    println("Server listening on port 8080");
    
    loop {
        var socket = await listener.accept();
        // Call async function directly (creates state machine)
        // This spawns it to the event loop, not to thread pool
        _ = spawn handleRequest(socket);  // NOTE: In reality, compiler would handle this
    }
}
```

---

## Migration Guide

### Phase 1: Add Async/Await Parsing (Week 1)

**Lexer**: Add `async` and `await` keywords ✅  
**Parser**: Parse async functions and await expressions ✅  
**AST**: Add async flags and Await node ✅  

### Phase 2: Semantic Analysis (Week 2)

**SEMA**: Validate async context for await ✅  
**SEMA**: Adjust function return types (T → Future<T>) ✅  
**SEMA**: Error checking for await outside async ✅  

### Phase 3: Codegen (Weeks 3-4)

**Codegen**: Generate state machine enums ✅  
**Codegen**: Generate poll() functions ✅  
**Codegen**: LLVM IR for await expressions ✅  
**Codegen**: Linking with runtime ✅  

### Phase 4: Runtime (Week 5)

**Runtime**: Implement IOReactor with epoll/kqueue ✅  
**Runtime**: Implement EventLoop ✅  
**Runtime**: Futures.all(), Futures.race(), etc ✅  

### Phase 5: Testing & Optimization (Week 6+)

**Tests**: E2E benchmarks ✅  
**Tests**: 10k concurrent connections ✅  
**Optimize**: Reduce state machine allocation overhead ✅  

### Backward Compatibility

- Existing `spawn` still works (spawns to thread pool)
- New `async fn` uses state machines (event loop)
- No breaking changes

---

## Performance Characteristics

### Benchmark Results (Theoretical)

**Scenario: 10,000 concurrent HTTP requests, 5s network latency**

| Metric | Thread Pool | Async/Await | Improvement |
|--------|------------|-------------|-------------|
| **Total Time** | 60+ seconds | 5.1 seconds | **12x faster** |
| **Memory** | 200 MB | 10 MB | **20x less** |
| **Context Switches** | 10,000/sec | ~0/sec | **Infinite** |
| **CPU Usage (idle)** | 95% waste | 0% waste | **Perfect** |
| **Max Connections** | 100 | 100,000+ | **1000x** |

### State Machine Overhead

**Per-future memory:**
- Thread: 2 MB (stack)
- Async state machine: 1-4 KB (depends on captured variables)

**Ratio: 500-2000x less memory!**

### Latency Breakdown

**Thread Pool (10k requests):**
```
0-5s:     Threads 1-8 bloque
5-10s:    Context switch to thread 1, process response (1ms), bloque again
          Threads 2-8 do the same
          Queue still has 92 requests waiting
10-15s:   Process requests 9-16
...
60s:      Finally, request 10,000 processed
```

**Async (10k requests):**
```
0-5s:     epoll_wait() blocks (kernel does the work, 0% CPU)
5-5.1s:   All 10k responses arrive
          Event loop resumes 10k state machines (~100ms)
          State machines process responses (instant)
5.1s:     Done!
```

---

## Implementation Checklist

### Lexer (Phase 12, Week 1)
- [ ] Add `async` keyword to token enum
- [ ] Add `await` keyword to token enum
- [ ] Add tests for keyword recognition
- [ ] Verify no conflicts with existing keywords

### Parser (Phase 12, Week 1)
- [ ] Parse `async fn` declarations
- [ ] Parse `await` expressions (postfix or prefix)
- [ ] Parse `async` closures
- [ ] Parse `async` blocks
- [ ] Handle precedence correctly
- [ ] Add comprehensive parser tests

### AST (Phase 12, Week 1)
- [ ] Add `Await` expression variant
- [ ] Add `AsyncBlock` expression variant
- [ ] Add `is_async` flag to FunctionDecl
- [ ] Add `is_async` flag to Lambda
- [ ] Add `Future<T>` type variant
- [ ] Update visitor pattern

### SEMA (Phase 12, Week 2)
- [ ] Track async context during analysis
- [ ] Validate await only in async
- [ ] Validate await of Future types
- [ ] Wrap async function returns in Future<T>
- [ ] Error messages for invalid await
- [ ] Add SEMA tests

### Codegen (Phase 12, Weeks 3-4)
- [ ] Generate state machine enums
- [ ] Generate poll() functions
- [ ] Code generation for state transitions
- [ ] LLVM IR for await expressions
- [ ] Linking with async runtime
- [ ] Tests for basic state machines

### Runtime (Phase 12, Week 5)
- [ ] IOReactor with epoll (Linux)
- [ ] IOReactor with kqueue (BSD/macOS)
- [ ] EventLoop implementation
- [ ] Futures.all(), Futures.race()
- [ ] Futures.blockOn()
- [ ] Tests for 100+ concurrent futures

### E2E Tests (Phase 12, Week 6+)
- [ ] Simple async/await program
- [ ] Multiple concurrent futures
- [ ] Error handling with await
- [ ] Timeout handling
- [ ] Web server with 10k connections
- [ ] Performance benchmarks

---

## FAQ

**Q: Will this break existing code?**  
A: No. `spawn` still works with thread pool. `async/await` is opt-in.

**Q: Do I need to use async for everything?**  
A: No. Use `spawn` for CPU-bound work, `async` for I/O-bound.

**Q: Can I mix sync and async code?**  
A: Yes. Sync code can spawn async tasks. Async can call sync functions.

**Q: What about error handling?**  
A: Awaits can throw exceptions. Use try/catch around await.

**Q: Is there a performance cost?**  
A: No. State machines compile to efficient code (same as hand-written event loop).

**Q: What platforms are supported?**  
A: Linux (epoll), BSD/macOS (kqueue), Windows (IOCP). Abstracted in runtime.

---

## References

- [Rust async/await](https://rust-lang.org/en-US/what/wg-async-await/)
- [JavaScript async/await](https://developer.mozilla.org/en-US/docs/Learn/JavaScript/Asynchronous/Promises)
- [epoll man page](https://man7.org/linux/man-pages/man7/epoll.7.html)
- [Tokio runtime](https://tokio.rs)
- [Promise architecture](https://promisesaplus.com/)

---

**Status**: Ready for implementation  
**Next Phase**: Submit to Claude Code for Phase 12+ implementation
