//! IR-text guard for what an access through a raw pointer claims.
//!
//! `ptr<T>` is how a program reinterprets memory, so an access through one
//! states neither of the two things a named slot's access states: not the Axle
//! type of the bytes (`!tbaa`), and not the natural alignment of the address.
//! Both are promises about an address the program computed, and both are false
//! for a word written at a byte offset into a buffer.
//!
//! Neither can be caught by running the sample on x86: an over-aligned access
//! executes fine there, and the dropped store the alias tag licensed needs an
//! optimiser that happens to exploit it. So the guard reads the IR.
//!
//! The sample carries the contrast, because a rule stated as a constant would
//! pass half of this: the `i8[]` element reads beside the raw accesses *must*
//! keep their `!tbaa`, or the fix has been applied by disabling the metadata
//! everywhere, which costs every program that never touches a raw pointer.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/unsafe/ptr_store_read_back_as_bytes.axle";

/// One memory access in the emitted IR.
struct Access {
    /// The whole instruction line, for a message that shows what was found.
    line: String,
    alignment: Option<u32>,
    tagged: bool,
}

fn alignment_of(line: &str) -> Option<u32> {
    line.rsplit_once("align ")?
        .1
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// Every load and store whose pointer operand traces to an `inttoptr` — the
/// shape `addr as ptr<T>` lowers to, and the only way a raw pointer is made.
///
/// The trace is one hop through a `getelementptr`, which is what `p[i]` adds;
/// anything further would be a pointer the sample does not build.
fn raw_pointer_accesses(ir: &str) -> Vec<Access> {
    let mut raw: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for line in ir.lines().map(str::trim) {
        if let Some((name, rhs)) = line.split_once(" = ") {
            let name = name.trim().to_string();
            if rhs.starts_with("inttoptr ") {
                raw.push(name);
                continue;
            }
            if rhs.starts_with("getelementptr") && raw.iter().any(|r| rhs.contains(r.as_str())) {
                raw.push(name);
                continue;
            }
        }
        let is_access = line.starts_with("store ") || line.contains(" = load ");
        if is_access && raw.iter().any(|r| line.contains(r.as_str())) {
            out.push(Access {
                line: line.to_string(),
                alignment: alignment_of(line),
                tagged: line.contains("!tbaa"),
            });
        }
    }
    out
}

#[test]
fn raw_pointer_access_states_neither_its_type_nor_its_alignment() {
    let ir = emit_ir(&workspace_root().join(SAMPLE), OptLevel::O1)
        .expect("O1 emit of the raw-pointer punning sample");
    let accesses = raw_pointer_accesses(&ir);

    assert!(
        accesses.len() >= 4,
        "the sample writes a u32, a u64 and an element through a raw pointer and \
         reads one back, so at least four accesses must trace to an `inttoptr` — \
         found {}, which means this test is reading nothing:\n{ir}",
        accesses.len()
    );
    for access in &accesses {
        assert_eq!(
            access.alignment,
            Some(1),
            "an access through a raw pointer is a byte offset into a buffer, so \
             the natural alignment is a promise nothing makes:\n  {}",
            access.line
        );
        assert!(
            !access.tagged,
            "a `!tbaa` tag on a reinterpreting access tells LLVM the bytes are \
             only ever read at this type, which is what the read beside it \
             contradicts:\n  {}",
            access.line
        );
    }

    // The contrast: the array's own element reads keep their tag, so the rule
    // is about the raw pointer and not about the metadata as a whole.
    let tagged_bytes = ir
        .lines()
        .map(str::trim)
        .filter(|l| l.contains(" = load i8,") && l.contains("!tbaa"))
        .count();
    assert!(
        tagged_bytes > 0,
        "the `i8[]` element reads must still carry `!tbaa` — dropping it \
         everywhere would pass the assertions above and cost every program \
         that never touches a raw pointer:\n{ir}"
    );
}
