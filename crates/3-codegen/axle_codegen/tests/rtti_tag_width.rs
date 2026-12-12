//! IR-shape gate: every instruction that touches a class's `__type_id` — the
//! stamp, the two loads, the trait `switch` and the `is` compare chain — does
//! so at the one width `axle_common::abi::rtti::TAG_KIND` declares.
//!
//! The tag is an identity that crosses compilations: one unit stamps it, a
//! different one switches on it. LLVM already refuses a *one-sided* width
//! change — a `switch i64` over `i32` case labels fails verification, and the
//! stdlib's own build stops there. What it accepts, and what this gate is for,
//! is a reader re-spelled **consistently**: an `i64` load compared against
//! `i64` labels is valid IR that reads eight bytes where four were stamped, so
//! every case misses and the dispatch aborts on a receiver whose class plainly
//! implements the trait.
//!
//! The property is only observable in the *emitted* IR, so it is asserted on
//! the pre-optimisation module: the `-O0` pipeline folds the `is` chain into a
//! switch and would hide which width each site asked for.
//!
//! The expected spelling is derived from `TAG_KIND` rather than written out, so
//! a deliberate change of the declared width moves the gate with the code. What
//! goes red is a *site* that names a width of its own — the drift the
//! `rtti_tag` doors exist to make unspellable.
//!
//! Two things are deliberately out of scope. The slot's own declared width is
//! not read back: LLVM prints a class body as a bare tuple and which field
//! holds the tag depends on the class family, and a slot wider than the stamp
//! is harmless precisely because the stamp and the readers agree — which is
//! what is checked here. And a throwable class's trailing slot answers to a
//! different contract (`EXCEPTION_CLASS_ID_KIND`, the id the runtime's registry
//! hands back); the two kinds are the same width, so no text gate can tell them
//! apart. That one is held by the `const _` assertion tying the kind to
//! `NO_CLASS_ID`.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;

use axle_common::abi::rtti::TAG_KIND;

use axle_codegen_lowering::labels;

mod common;

use common::{merged_stdlib_metadata, raw_ir_of, sweep_corpus};

/// A sample that touches no tag at all proves nothing about how tags are
/// touched, so each run asserts it saw every shape it is about.
const MIN_SITES_OBSERVED: usize = 1;

/// The corpus sample that exercises all four shapes in one module: three
/// classes implementing a trait (stamp + `switch`) and an `is` narrowing over
/// them (`load` + `icmp`).
const FOCUSED_SAMPLE: &str = "oop/trait_is_narrowing.axle";

/// Every width a module asked for when reaching a `__type_id` slot, split by
/// the operation that asked. Kept apart rather than summed because which one
/// disagrees says which side of the bridge drifted: a lone `stores` mismatch is
/// the layout, a lone `loads` one is a reader.
#[derive(Default)]
struct TagSites {
    stores: Vec<String>,
    loads: Vec<String>,
    switches: Vec<String>,
    compares: Vec<String>,
}

impl TagSites {
    fn total(&self) -> usize {
        self.stores.len() + self.loads.len() + self.switches.len() + self.compares.len()
    }

    /// Every width token that is not `expected`, named by its operation.
    fn disagreeing(&self, expected: &str) -> Vec<String> {
        let named = [
            ("store", &self.stores),
            ("load", &self.loads),
            ("switch", &self.switches),
            ("icmp", &self.compares),
        ];
        named
            .iter()
            .flat_map(|(op, widths)| {
                widths
                    .iter()
                    .filter(|w| w.as_str() != expected)
                    .map(move |w| format!("{op} at {w}"))
            })
            .collect()
    }
}

/// The LLVM integer type token following `keyword` on `line`, when it is one.
///
/// LLVM writes the operand type immediately after the opcode in all four
/// shapes here (`store i32 7, …`, `= load i32, …`, `switch i32 %t`,
/// `icmp eq i32 %t`), so one reader serves them all.
fn width_after(line: &str, keyword: &str) -> Option<String> {
    let rest = line.split_once(keyword)?.1.trim_start();
    let token = rest.split([',', ' ']).next()?;
    let is_int_type =
        token.len() > 1 && token.starts_with('i') && token[1..].bytes().all(|b| b.is_ascii_digit());
    is_int_type.then(|| token.to_string())
}

/// Collect the width every `__type_id` touch in `ir` asked for.
///
/// Keyed on the emitter's own labels rather than on a spelling: the values are
/// named by `labels::LL_*`, and LLVM suffixes a repeated name (`rtti_tag_ptr5`)
/// rather than renaming it, so a prefix match finds every occurrence.
fn tag_sites(ir: &str) -> TagSites {
    let mut sites = TagSites::default();
    for line in ir.lines() {
        let trimmed = line.trim_start();
        if line.contains(&format!("ptr %{}", labels::LL_RTTI_TAG_PTR)) {
            sites.stores.extend(width_after(line, "store "));
        }
        if trimmed.starts_with(&format!("%{}", labels::LL_RTTI_TAG_LOAD))
            || trimmed.starts_with(&format!("%{}", labels::LL_TRAIT_TAG_LOAD))
        {
            sites.loads.extend(width_after(line, "= load "));
        }
        if line.contains(&format!("%{}", labels::LL_TRAIT_TAG_LOAD)) {
            sites.switches.extend(width_after(line, "switch "));
        }
        if line.contains(&format!("%{}", labels::LL_RTTI_TAG_LOAD)) {
            sites.compares.extend(width_after(line, "icmp eq "));
        }
    }
    sites
}

/// `i32` for a 32-bit `TAG_KIND` — the spelling LLVM prints for the declared
/// width, computed rather than written so the gate follows the constant.
fn expected_width() -> String {
    format!("i{}", TAG_KIND.bits())
}

fn focused_sample_path() -> PathBuf {
    common::samples_dir().join(FOCUSED_SAMPLE)
}

/// The stamp, the `is` load, the trait load, the `switch` and the `icmp` chain
/// all reach the slot at the declared width, in one module that emits all five.
#[test]
fn test_trait_and_is_program_touches_the_tag_only_at_the_declared_width() {
    let path = focused_sample_path();
    let source = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("the focused sample {path:?} must be readable: {e}"));
    let ir = raw_ir_of(&source, &merged_stdlib_metadata()).unwrap_or_else(|stage| {
        panic!("the focused sample must reach codegen, stopped at {stage}")
    });

    let sites = tag_sites(&ir);
    let expected = expected_width();
    assert!(
        sites.disagreeing(&expected).is_empty(),
        "these sites reached the __type_id slot at a width TAG_KIND does not \
         declare ({expected}): {:#?}",
        sites.disagreeing(&expected)
    );
    for (op, count) in [
        ("store", sites.stores.len()),
        ("load", sites.loads.len()),
        ("switch", sites.switches.len()),
        ("icmp", sites.compares.len()),
    ] {
        assert!(
            count >= MIN_SITES_OBSERVED,
            "{FOCUSED_SAMPLE} emitted no tag {op} — the gate would pass on a \
             module that never touches a tag"
        );
    }
}

/// The same property over every `compile_pass` sample, so the tag touches no
/// focused source reaches are covered too.
#[test]
fn test_compile_pass_corpus_touches_the_tag_only_at_the_declared_width() {
    let expected = expected_width();
    let seen = RefCell::new(0usize);
    sweep_corpus(|name, ir| {
        let sites = tag_sites(ir);
        let wrong = sites.disagreeing(&expected);
        assert!(
            wrong.is_empty(),
            "{name} reached the __type_id slot at a width TAG_KIND does not \
             declare ({expected}): {wrong:#?}"
        );
        *seen.borrow_mut() += sites.total();
    });
    assert!(
        *seen.borrow() >= MIN_SITES_OBSERVED,
        "the sweep saw no __type_id touch at all — the corpus walk or the label \
         match collapsed, and the gate would pass vacuously"
    );
}
