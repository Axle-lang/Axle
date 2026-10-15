//! IR-text guard for the alignment a raw-pointer access may state once sema has
//! proved it.
//!
//! An access through a `ptr<T>` defaults to `align 1`: the address is a byte
//! offset the program computed. Where the pointer is derived from a buffer the
//! same function allocated and the element index has a known divisor, sema
//! stamps the alignment it proved and the access states it — still without any
//! alias tag, range or definedness claim. The failure modes are opposite and both
//! are guarded here: an access that should state `align 4` and states `1` loses
//! the optimisation, and one that states `4` for an address it cannot show to be
//! a multiple is an overstated promise the optimiser may act on.
//!
//! The first sample carries both halves in one function, because a rule that
//! stated `4` everywhere would pass half of this: the word written one byte into
//! the buffer straddles two aligned ones and must keep `align 1`. The second
//! sample is the other contrast: every pointer there comes from an `i64`, which
//! no allocation is visible behind, so nothing may be claimed.
//!
//! The first is read from the module **as codegen emitted it**: a later LLVM pass
//! may raise an alignment it can infer itself, and this guard is about what Axle
//! states, not about what survives.

use axle_codegen::OptLevel;

use super::support::{emit_ir, function_bodies, raw_ir, workspace_root};

const ALLOCATED: &str = "tests/samples/compile_pass/unsafe/ptr_aligned_after_malloc.axle";
const FROM_AN_ADDRESS: &str = "tests/samples/compile_pass/unsafe/ptr_store_read_back_as_bytes.axle";

/// The `i32` constant `skewed[0] = 0x01020304` stores, which no other access in
/// the sample writes — how the one unproven access is found.
const STRADDLING_STORE: &str = "i32 16909060";

/// Everything an access may claim about its bytes rather than its address.
const BYTE_CLAIMS: [&str; 4] = ["!tbaa", "!range", "!noundef", "!align"];

/// One memory access in the emitted IR.
struct Access {
    line: String,
    alignment: Option<u32>,
}

impl Access {
    fn of(line: &str) -> Access {
        Access {
            line: line.to_string(),
            alignment: alignment_of(line),
        }
    }

    fn claims_about_bytes(&self) -> Vec<&'static str> {
        BYTE_CLAIMS
            .into_iter()
            .filter(|claim| self.line.contains(claim))
            .collect()
    }
}

fn alignment_of(line: &str) -> Option<u32> {
    line.rsplit_once("align ")?
        .1
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// The `i32` loads and stores of the function that holds the straddling store.
fn word_accesses(ir: &str) -> Vec<Access> {
    let body = function_bodies(ir)
        .into_iter()
        .find(|body| body.contains(STRADDLING_STORE))
        .unwrap_or_else(|| panic!("no function stores `{STRADDLING_STORE}`:\n{ir}"));
    body.lines()
        .map(str::trim)
        .filter(|l| l.starts_with("store i32 ") || (l.contains(" = load i32,")))
        .map(Access::of)
        .collect()
}

#[test]
fn raw_access_after_malloc_states_the_proven_alignment_and_nothing_else() {
    let ir = raw_ir(ALLOCATED);
    // A named slot's accesses carry an alias tag; the accesses through a raw
    // pointer are the ones that do not, so the tag separates the two.
    let raw: Vec<Access> = word_accesses(&ir)
        .into_iter()
        .filter(|a| !a.line.contains("!tbaa"))
        .collect();

    for access in &raw {
        assert!(
            access.claims_about_bytes().is_empty(),
            "a raw access states an address property only — found {:?} on:\n  {}",
            access.claims_about_bytes(),
            access.line
        );
    }

    let (unproven, proven): (Vec<&Access>, Vec<&Access>) =
        raw.iter().partition(|a| a.alignment == Some(1));

    assert_eq!(
        unproven.len(),
        1,
        "exactly the word written one byte into the buffer is unprovable:\n{}",
        raw.iter()
            .map(|a| a.line.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        unproven[0].line.contains(STRADDLING_STORE),
        "the unprovable access must be the straddling store:\n  {}",
        unproven[0].line
    );

    assert!(
        proven.len() >= 4,
        "the store and load loops and the two reads through `words` all index a \
         buffer `malloc` returned by a multiple of four — found {}:\n{ir}",
        proven.len()
    );
    for access in proven {
        assert_eq!(
            access.alignment,
            Some(4),
            "a `u32` element of a 16-aligned buffer is 4-aligned, and the claim is \
             capped at the element:\n  {}",
            access.line
        );
    }
}

/// Every pointer here is an `i64` converted back, behind which no allocation is
/// visible — so every access through one keeps byte alignment.
#[test]
fn raw_access_from_an_address_keeps_byte_alignment() {
    let path = workspace_root().join(FROM_AN_ADDRESS);
    let ir = emit_ir(&path, OptLevel::O1)
        .unwrap_or_else(|e| panic!("O1 emit of {FROM_AN_ADDRESS} failed: {e:?}"));

    // One hop from an `inttoptr` through a `getelementptr`, which is what
    // `p[i]` and `(*p).f` each add.
    let mut derived: Vec<String> = Vec::new();
    let mut accesses = Vec::new();
    for line in ir.lines().map(str::trim) {
        if let Some((name, rhs)) = line.split_once(" = ") {
            let from_an_address = rhs.starts_with("inttoptr ")
                || (rhs.starts_with("getelementptr")
                    && derived.iter().any(|d| rhs.contains(d.as_str())));
            if from_an_address {
                derived.push(name.trim().to_string());
                continue;
            }
        }
        let is_access = line.starts_with("store ") || line.contains(" = load ");
        if is_access && derived.iter().any(|d| line.contains(d.as_str())) {
            accesses.push(Access::of(line));
        }
    }

    assert!(
        accesses.len() >= 2,
        "{FROM_AN_ADDRESS} writes through pointers made from an `i64`, so its \
         accesses must trace to an `inttoptr` — found {}:\n{ir}",
        accesses.len()
    );
    for access in &accesses {
        assert_eq!(
            access.alignment,
            Some(1),
            "no allocation is visible behind an address held in an `i64`, so the \
             access may claim nothing:\n  {}",
            access.line
        );
    }
}
