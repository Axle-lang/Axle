//! A store into an owned local ends one generation of its value: what the
//! store displaces is released, and what it stores is released by the name that
//! outlives the rest.
//!
//! Each program is read off the lowered HIR: the releases `grow` carries, and
//! which locals they name. The shapes are the ones a growing buffer is written
//! in.

use axle_hir::{HirFunction, HirProgram, LocalId};

use super::tier_probe::{Placements, Releases};
use super::{analyze_code_uninlined, user_fn};

/// Releases of an array buffer a replacement loop carries: the one before the
/// store that displaces the old buffer, and the one at the exit of the name
/// holding the last.
const RELEASES_OF_A_REPLACED_BUFFER: usize = 2;

fn local_named(f: &HirFunction, name: &str) -> LocalId {
    f.locals
        .iter()
        .find(|l| l.name == name)
        .map(|l| l.id)
        .expect("the fixture declares the local")
}

fn grow_program(body: &str) -> HirProgram {
    analyze_code_uninlined(&format!(
        "fn grow(total : i32) : i32 {{
            let mut buf : i8[] = new i8[64];
            let mut used : i32 = 0;
            {body}
            return buf.length as i32;
        }}
        fn main() : i32 {{ return grow(1000) - 1000; }}"
    ))
}

/// The copy is one element, not a loop: a copy loop is folded into a `realloc`
/// that consumes the displaced buffer itself, so only a copy the idiom leaves
/// alone leaves the store a release to emit.
#[test]
fn test_replaced_buffer_loop_releases_the_displaced_buffer_and_the_last() {
    let program = grow_program(
        "while (used < total) {
            let mut bigger : i8[] = new i8[(used + 128) as i64];
            bigger[0] = buf[0];
            buf = bigger;
            used = used + 64;
        }",
    );
    let releases = Releases::of(&program, "grow");
    assert_eq!(releases.array_total(), RELEASES_OF_A_REPLACED_BUFFER);
}

/// The block-local no longer owns what `buf` holds: a release naming it would
/// free the block `buf` reads after the loop body ends.
#[test]
fn test_replaced_buffer_loop_never_releases_the_block_local_it_moved_out() {
    let program = grow_program(
        "while (used < total) {
            let mut bigger : i8[] = new i8[(used + 128) as i64];
            for (i of 0..used) { bigger[i] = buf[i]; }
            buf = bigger;
            used = used + 64;
        }",
    );
    let bigger = local_named(user_fn(&program, "grow"), "bigger");
    let releases = Releases::of(&program, "grow");
    assert!(
        !releases.operands.contains(&bigger),
        "a release of `bigger` frees the buffer `buf` holds: {:?}",
        releases.operands
    );
}

/// The copy is one element for the reason the loop case above gives.
#[test]
fn test_replaced_buffer_under_an_if_releases_the_displaced_buffer_and_the_last() {
    let program = grow_program(
        "while (used < total) {
            if (used + 64 > buf.length) {
                let mut bigger : i8[] = new i8[(used + 8192) as i64];
                bigger[0] = buf[0];
                buf = bigger;
            }
            used = used + 64;
        }",
    );
    let bigger = local_named(user_fn(&program, "grow"), "bigger");
    let releases = Releases::of(&program, "grow");
    assert_eq!(releases.array_total(), RELEASES_OF_A_REPLACED_BUFFER);
    assert!(!releases.operands.contains(&bigger));
}

/// The releases a replacement loop carries when one arm stores and leaves: the
/// one before each of the two stores, and the exit of the name holding the last.
const RELEASES_OF_A_BUFFER_REPLACED_ON_TWO_PATHS: usize = 3;

/// `if (..) { buf = bigger; break; } buf = bigger;` — each store is the last
/// word on `bigger` on its own path, so each hands the buffer over and the next
/// round releases it.
#[test]
fn test_replaced_buffer_with_a_store_before_a_break_releases_every_generation() {
    let program = grow_program(
        "while (used < total) {
            let mut bigger : i8[] = new i8[(used + 128) as i64];
            bigger[0] = buf[0];
            if (used > 500) {
                buf = bigger;
                break;
            }
            buf = bigger;
            used = used + 64;
        }",
    );
    let bigger = local_named(user_fn(&program, "grow"), "bigger");
    let releases = Releases::of(&program, "grow");
    assert_eq!(
        releases.array_total(),
        RELEASES_OF_A_BUFFER_REPLACED_ON_TWO_PATHS
    );
    assert!(!releases.operands.contains(&bigger));
}

/// The call reads the buffer it replaces, so the release follows the store.
#[test]
fn test_buffer_replaced_through_a_call_releases_the_displaced_buffer_after_the_store() {
    let program = analyze_code_uninlined(
        "fn growTo(buf : i8[], used : i32, room : i32) : i8[] {
            let mut n : i8[] = new i8[room as i64];
            for (i of 0..used) { n[i] = buf[i]; }
            return n;
        }
        fn grow(total : i32) : i32 {
            let mut buf : i8[] = new i8[64];
            let mut used : i32 = 0;
            while (used < total) {
                buf = growTo(buf, used, used + 128);
                used = used + 64;
            }
            return buf.length as i32;
        }
        fn main() : i32 { return grow(1000) - 1000; }",
    );
    let releases = Releases::of(&program, "grow");
    assert_eq!(releases.array_total(), RELEASES_OF_A_REPLACED_BUFFER);
}

/// The source is read after the store, so the displaced buffer is not proven
/// unique and stays unreleased; the target still holds the release of what it
/// joined, so the block-local is not released under it.
#[test]
fn test_store_from_a_local_read_afterwards_moves_the_release_without_reclaiming() {
    let program = grow_program(
        "while (used < total) {
            let mut bigger : i8[] = new i8[(used + 128) as i64];
            buf = bigger;
            bigger[0] = 1;
            used = used + 64;
        }",
    );
    let bigger = local_named(user_fn(&program, "grow"), "bigger");
    let releases = Releases::of(&program, "grow");
    assert!(!releases.operands.contains(&bigger));
    assert_eq!(releases.array_total(), 1, "only the exit of `buf`");
}

const TAG_PRELUDE: &str = "class Log { pub n : i32 = 0; }
class Tag {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    drop() { self.log.n = self.log.n * 10 + self.v; }
}
";

/// The two objects `prev = cur` passes between a slot's values: the one the
/// slot is declared with and the one stored into it.
const OBJECTS_THE_SLOT_HOLDS: usize = 2;

/// `prev = cur` stores an object with a destructor into a reassigned slot, so
/// every value the slot holds lives in one tier — the arena, which nothing in
/// the frame outlives. Each object registers its destructor and the rewind
/// drains them; the store releases nothing, since a release there would run the
/// displaced destructor a second time.
#[test]
fn test_object_reassigned_from_another_local_drains_both_objects_at_the_rewind() {
    let program = analyze_code_uninlined(&format!(
        "{TAG_PRELUDE}
        fn scenario(log : Shared<Log>) : void {{
            let mut prev : Tag = new Tag(1, log);
            let cur : Tag = new Tag(2, log);
            prev = cur;
        }}
        fn main() : i32 {{ return 0; }}"
    ));
    let placed = Placements::of(&program, "scenario");
    let tags = placed.arena_of("Tag");
    assert_eq!(
        tags.len(),
        OBJECTS_THE_SLOT_HOLDS,
        "both values of the slot share its tier: {placed:?}"
    );
    assert!(tags.iter().all(|site| site.registers_finalizer));
    let releases = Releases::of(&program, "scenario");
    assert_eq!(releases.object_total(), 0, "the store runs no destructor");
}
