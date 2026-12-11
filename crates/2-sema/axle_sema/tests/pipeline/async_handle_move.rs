//! Which scope releases a handle-class local passed to an `async` callee, read
//! off a program the real front end produced.
//!
//! The end-to-end sample `concurrency/async_socket_moved_into_handler.axle`
//! exits 0 whichever scope releases, and a missing release shows only as RSS:
//! counting the statements the pass emitted is the observation that separates
//! the answers.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use super::{analyze_code, count_stmts};

/// How many compiler-inserted handle closes the named function's body carries.
fn handle_closes(program: &HirProgram, function: &str) -> usize {
    count_stmts(program, function, |kind| {
        matches!(kind, HirStmtKind::CloseStdlibHandle { .. })
    })
}

/// Two acceptors that differ only in the convention of the function `peer` is
/// passed to: an `async` handler takes it, a sync reader borrows it.
const ACCEPTORS: &str = "use std::net::ServerSocket;\n\
     use std::net::Socket;\n\
     async fn handle(peer : Socket) : i32 ! IOException, IllegalArgumentException {\n\
         let msg : string = await peer.readAsync(64);\n\
         peer.close();\n\
         return 1;\n\
     }\n\
     fn peek(peer : Socket) : i32 { return 1; }\n\
     async fn acceptOne(srv : ServerSocket) : i32 ! IOException, IllegalArgumentException {\n\
         let peer : Socket = await srv.acceptAsync();\n\
         let h : Future<i32> = handle(peer);\n\
         return await h;\n\
     }\n\
     async fn acceptAndPeek(srv : ServerSocket) : i32 ! IOException {\n\
         let peer : Socket = await srv.acceptAsync();\n\
         return peek(peer);\n\
     }\n";

/// **A handle passed to an `async` callee is still closed here.**
///
/// What the callee's coroutine frame captures is a copy of the `i64` registry
/// index, so the registration behind it gained no owner and this scope lost
/// none. Reading the capture as a move left the slot to nobody — the acceptor
/// withheld its close and the handler, whose parameter is borrowed, adopted
/// nothing — which is one leaked registration per accepted connection.
///
/// The other answer is worse than a leak: a caller may go on using a handle
/// after the coroutine it passed it to has finished, so releasing at the
/// callee's exit is a use-after-free.
#[test]
fn test_drop_insertion_handle_passed_to_an_async_callee_is_closed_by_the_caller() {
    let program = analyze_code(ACCEPTORS).expect("the fixture compiles");
    assert_eq!(
        handle_closes(&program, "acceptOne"),
        1,
        "the acceptor owns `peer`'s registration across the handler's whole life"
    );
}

/// The handler's half, and the control that keeps the one above from being two
/// releases of one slot: the callee holds a copy of the index and owes nothing.
/// Its `peer.close()` is not this statement — `close` shuts the connection
/// down and may be called twice, where the registration is handed back exactly
/// once.
#[test]
fn test_drop_insertion_async_callee_holding_a_handle_copy_closes_nothing() {
    let program = analyze_code(ACCEPTORS).expect("the fixture compiles");
    assert_eq!(
        handle_closes(&program, "handle"),
        0,
        "a borrowed parameter adopts no registration"
    );
}

/// The sync control: a borrow hands nothing over either, so both conventions
/// give the same count. It pairs with the handler's zero above — a counter
/// that answered 1 everywhere would satisfy the first test while seeing
/// nothing.
#[test]
fn test_drop_insertion_handle_borrowed_by_sync_callee_is_closed_once_here() {
    let program = analyze_code(ACCEPTORS).expect("the fixture compiles");
    assert_eq!(
        handle_closes(&program, "acceptAndPeek"),
        1,
        "a borrow hands nothing over, so this scope still owes the close"
    );
}
