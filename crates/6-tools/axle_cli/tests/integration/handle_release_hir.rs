//! A stdlib handle class is an `i64` registry index, and **at most** one scope
//! hands it back. These hold the two shapes where that scope was nobody, and
//! the one where it was a scope too many.
//!
//! The first failure is silent: a registry entry nothing releases costs a
//! registration per call and shows up only as RSS, so no sample exits non-zero
//! for it and no diagnostic names it. The second is not silent at all — a slot
//! handed back under a live reader is read through a recycled index, and
//! `handles::release` reconstructing the same `Box` twice is a SIGSEGV.
//!
//! Read off the HIR rather than the IR because the question is *which scope
//! sema charged with the release* — `__release` is one runtime call wherever
//! it is emitted, and the IR cannot say which binding it was emitted for.

use super::support::{emit_hir, workspace_root};

/// `close_stdlib_handle` is how `HirStmtKind::CloseStdlibHandle` prints.
const RELEASE: &str = "close_stdlib_handle";

/// The reader that hands a stream's index to a `Wire` and returns it — the
/// shape where a scope must release nothing.
const ESCAPED_INDEX_SAMPLE: &str =
    "tests/samples/compile_pass/net/http_loopback_pipelined_two_messages.axle";

/// The acceptor of the http_server benchmark's `batch()` / `handle()` split:
/// the one shape the corpus exercises where a handle crosses into a coroutine
/// frame.
const SERVER: &str = "tests/bench/http_server/server.axle";

/// A handle-class local acquired from a native call, held to scope exit.
const ACCEPT_SAMPLE: &str =
    "tests/samples/compile_pass/concurrency/async_socket_moved_into_handler.axle";

fn hir_of(sample: &str) -> String {
    let path = workspace_root().join(sample);
    emit_hir(&path).unwrap_or_else(|e| panic!("{sample} must compile: {e}"))
}

/// The body of the named function in an HIR dump — from its header to the
/// closing `},` at the same indentation.
fn function_body(hir: &str, name: &str) -> String {
    let header = format!(" {name} {{");
    hir.lines()
        .skip_while(|l| !l.ends_with(&header))
        .take_while(|l| !l.starts_with("    },"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A `Socket` passed to an `async fn` is captured into its coroutine frame as
/// a **copy of the index**, so the caller never stopped owning the slot — and
/// it is the caller that must hand it back.
///
/// Reading the capture as a move leaves the slot to nobody: the caller
/// withholds its release and the callee, whose parameter is borrowed, adopts
/// nothing — one registration per connection, for the life of the process.
#[test]
fn test_a_handle_passed_to_a_coroutine_is_released_by_the_caller() {
    let hir = hir_of(SERVER);

    let batch = function_body(&hir, "async batch");
    assert!(
        !batch.is_empty(),
        "the server must define `batch` — HIR:\n{hir}"
    );
    assert!(
        batch.contains(RELEASE),
        "the scope that accepted the peer must hand its registry slot back — \
         `batch` was:\n{batch}"
    );

    // The mirror: the callee must not release it too. The caller holds the
    // slot across the callee's whole life, so a second release there is the
    // double free this sample's header describes.
    let handle = function_body(&hir, "async handle");
    assert!(
        !handle.is_empty(),
        "the server must define `handle` — HIR:\n{hir}"
    );
    assert!(
        !handle.contains(RELEASE),
        "the coroutine holds a copy of the index, not the slot — it must \
         release nothing; `handle` was:\n{handle}"
    );
}

/// `acceptAsync()` mints a fresh registry entry. The acquisition proof read
/// the call's type for a bare `Socket` while a class return carries its `own`
/// wrapper, so the handle it obtained was storage this body could not prove it
/// held, and went unreleased.
#[test]
fn test_a_handle_minted_by_a_native_call_is_released_by_its_scope() {
    let hir = hir_of(ACCEPT_SAMPLE);

    let acceptor = function_body(&hir, "async acceptOne");
    assert!(
        !acceptor.is_empty(),
        "the sample must define `acceptOne` — HIR:\n{hir}"
    );
    assert!(
        acceptor.contains(RELEASE),
        "a handle minted by `acceptAsync()` is this scope's to hand back — \
         `acceptOne` was:\n{acceptor}"
    );
}

/// A handle whose registry index the body reads out as a bare `i64` is
/// released by nobody.
///
/// `ask` binds two streams over one socket and returns
/// `new Wire(inp.rawHandle(), false)`. The index it hands over outlives the
/// binding it came from, and an index is a number: no name in the HIR reaches
/// it, so no later scope can be charged with the release either. Handing the
/// slot back here is what the reader then reads through — the entry is gone,
/// every read raises `IOException`, and a recycled index has
/// `handles::release` reconstruct one `Box` twice.
///
/// Counted rather than named, and that is the whole assertion: `ask` owes
/// **one** release, for the output stream whose index nothing reads out. Two
/// is the defect; zero is the over-correction — a rule reading "a stream is
/// never released" would leak one registration per request and pass any
/// assertion written as "not two".
#[test]
fn test_a_handle_whose_index_is_read_out_is_released_by_nobody() {
    let hir = hir_of(ESCAPED_INDEX_SAMPLE);

    let ask = function_body(&hir, "ask");
    assert!(
        !ask.is_empty(),
        "the sample must define `ask` — HIR:\n{hir}"
    );
    // What makes "exactly one" mean anything: the function binds two streams
    // and hands one of their indices to a value that outlives it. A sample
    // rewritten to bind one, or to return the stream itself, would satisfy the
    // count below while testing another shape.
    let streams = ask
        .lines()
        .filter(|l| l.contains(": SocketInputStream =") || l.contains(": SocketOutputStream ="))
        .count();
    assert_eq!(
        streams, 2,
        "this guard reads a function that binds two streams over one socket; \
         `ask` here binds {streams}:\n{ask}"
    );
    assert!(
        ask.contains("new Wire("),
        "…and hands one of their indices to a `Wire` that outlives it; `ask` \
         builds none:\n{ask}"
    );
    assert_eq!(
        ask.matches(RELEASE).count(),
        1,
        "`ask` owes exactly one release — the output stream's. The input \
         stream's index left in the returned `Wire`, so nobody may hand that \
         slot back:\n{ask}"
    );
}
