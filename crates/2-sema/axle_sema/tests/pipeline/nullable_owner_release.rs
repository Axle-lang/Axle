//! A local or a field typed `T[] | null` owns its buffer while it is not null,
//! read off a program the real front end produced.
//!
//! The type is the contract that the variable may be empty, so its releases
//! skip a null: the scope exit or the object's teardown, and the store of `null`
//! that supersedes a held buffer. The buffers are larger than a frame slot may be: a
//! small constant-count buffer that is only indexed lives in the frame and has
//! no release to count.

use axle_hir::stmt::HirStmtKind;

use super::{analyze_code, count_stmts};

fn buffer_releases(source: &str, function: &str) -> usize {
    let program = analyze_code(source).expect("the fixture compiles");
    count_stmts(&program, function, |kind| {
        matches!(
            kind,
            HirStmtKind::FreeArray { .. } | HirStmtKind::DropArray { .. }
        )
    })
}

/// **A nullable buffer is released when its scope ends.** It is not a plain
/// `T[]`, so nothing registered its release at all.
#[test]
fn test_nullable_array_local_is_released_at_scope_exit() {
    let releases = buffer_releases(
        "fn plain() : i32 {\n\
             let b : i32[] | null = new i32[20000];\n\
             return 0;\n\
         }\n",
        "plain",
    );
    assert_eq!(releases, 1);
}

/// **`x = null` releases the buffer it empties, and the scope exit stays.**
/// Two releases, one per path that can hold a buffer, and each is guarded
/// against the null the other leaves behind.
#[test]
fn test_null_assignment_to_a_nullable_array_local_releases_the_old_buffer() {
    let releases = buffer_releases(
        "fn go(cond : bool) : i32 {\n\
             var b : i32[] | null = new i32[20000];\n\
             if (cond) { b = null; }\n\
             return 0;\n\
         }\n",
        "go",
    );
    assert_eq!(releases, 2);
}

/// The control: a plain `T[]` local keeps exactly its one scope-exit release,
/// so the nullable path did not widen what the ordinary one does. The alias
/// names the buffer as a whole value; a buffer only indexed or measured lives in
/// the frame's arena and owes none.
#[test]
fn test_plain_array_local_keeps_its_single_release() {
    let releases = buffer_releases(
        "fn plain() : i32 {\n\
             let b : i32[] = new i32[20000];\n\
             let pinned : i32[] = b;\n\
             return 0;\n\
         }\n",
        "plain",
    );
    assert_eq!(releases, 1);
}

/// The confined twin of the control: nothing reaches the buffer but the frame,
/// so no scope-exit release is owed.
#[test]
fn test_plain_array_local_confined_to_its_frame_owes_no_release() {
    let releases = buffer_releases(
        "fn plain() : i32 {\n\
             let b : i32[] = new i32[20000];\n\
             return 0;\n\
         }\n",
        "plain",
    );
    assert_eq!(releases, 0);
}

const HOLDER: &str = "class Holder {
         pub buf : i32[] | null;
         constructor() { self.buf = new i32[20000]; }
     }
";

/// **A nullable buffer field is released when its object is.** No teardown was
/// synthesised for it at all, so the buffer outlived every `Holder`.
#[test]
fn test_nullable_array_field_is_released_by_the_objects_teardown() {
    let releases = buffer_releases(
        &format!(
            "{HOLDER}fn make() : void {{ let h = new Holder(); }}
"
        ),
        "Holder::__dtor",
    );
    assert_eq!(releases, 1);
}

/// **`h.buf = null` releases the buffer it empties.**
#[test]
fn test_null_assignment_to_a_nullable_array_field_releases_the_old_buffer() {
    let releases = buffer_releases(
        &format!(
            "{HOLDER}fn go(mut h : Holder) : void {{ h.buf = null; }}
"
        ),
        "go",
    );
    assert_eq!(releases, 1);
}
