//! End-to-end proof for the gather prefetch — the emitted IR, and the answer.
//!
//! The `tests/samples` harness compiles at `-O0`, where the transform is gated
//! off entirely, so nothing there can see whether the hint is emitted at all.
//! These tests compile the recognised and the refused shapes at `-O2` and read
//! what came out.
//!
//! Four claims, and each fails on a different regression:
//!
//! 1. **The hint is emitted** on a gather. A recognition that narrowed would
//!    leave this file green everywhere else and silently stop optimising.
//! 2. **The size test is emitted with it, and hoisted out of the loop.** A hint
//!    without its guard is the regression this file exists for: a large one on
//!    every gather over a table that fits in cache. A guard left inside the
//!    body is a
//!    call and a compare per iteration. Both are invisible to a behavioural
//!    test, which is why they are asserted on the IR.
//! 3. **The hint is absent** where the shape is refused. Asserted because the
//!    cost of a hint falls on the path where it does not pay, so a widened
//!    recognition is a regression on programs that asked for nothing.
//! 4. **The hint's address claims no `inbounds`, and the real access still
//!    does.** The miscompile tripwire, and the one the corpus-wide `inbounds`
//!    gate can no longer keep — it exempts this address by label, so the
//!    positive half of that exemption has to live somewhere, and this is it.
//!
//! Then the behaviour, on **both sides of the guard**: `AXLE_LLC_BYTES` forces
//! the runtime's answer, so the binary is run once with the test true and once
//! with it false. Without that override the branch taken would depend on the
//! cache of whatever machine ran CI, and one of the two paths would go
//! untested wherever the sample's table happened to land.

use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{self, SystemTime};
use std::{env, fs};

use axle_cli::pipeline::{
    compile_emit_with_opts, compile_to_binary_with_opts, EmitKind, PipelineOptions,
};
use axle_codegen::OptLevel;
use axle_common::abi::runtime_env;

use scratch::ScratchExe;

/// Joined to the clock in a scratch name: two tests of one process can read the
/// same nanosecond, and would then write and read each other's file.
static SCRATCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[path = "integration/scratch.rs"]
mod scratch;

/// The two samples this suite reads, under `tests/samples/compile_pass/`.
const HINTED: &str = "optimize/gather_prefetch_hints_a_scattered_read.axle";
const REFUSED: &str = "optimize/gather_prefetch_leaves_an_affine_read_alone.axle";

/// The intrinsic the hint lowers to, and the runtime query its guard reads.
const PREFETCH_CALL: &str = "@llvm.prefetch";
const LLC_CALL: &str = "@__axle_llc_bytes";
/// The block a passing size test branches into — named from `labels/`.
const HINT_BLOCK: &str = "%prefetch.hint";

/// Reading the samples rather than an inline string is deliberate: the shapes
/// live in the CONV-034 corpus, where they are also compiled and run, so an
/// assertion here cannot drift from a source nobody else checks.
fn sample(rel: &str) -> (String, PathBuf) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .expect("the crate sits three deep under the workspace root")
        .join("tests/samples/compile_pass")
        .join(rel);
    let src = fs::read_to_string(&root)
        .unwrap_or_else(|e| panic!("sample {} is readable: {e}", root.display()));
    (src, root)
}

/// A per-run scratch path, unique so two of these can link at once.
fn scratch_path(tag: &str, ext: &str) -> PathBuf {
    let dir = env::temp_dir().join("axle_gather_prefetch_opt");
    let _ = fs::create_dir_all(&dir);
    let nanos = SystemTime::now()
        .duration_since(time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let sequence = SCRATCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nonce = format!("{nanos}_{sequence}");
    dir.join(format!("{}_{}_{}.{}", tag, process::id(), nonce, ext))
}

/// Compile a sample to optimised textual IR — what the pass pipeline left, not
/// what codegen produced, because the hoist under test is LLVM's.
fn optimised_ir(rel: &str) -> String {
    let (src, path) = sample(rel);
    let out = scratch_path("ir", "ll");
    let opts = PipelineOptions {
        opt_level: OptLevel::O2,
        ..Default::default()
    };
    compile_emit_with_opts(
        &src,
        &path.to_string_lossy(),
        &out.to_string_lossy(),
        EmitKind::Llvm,
        opts,
    )
    .unwrap_or_else(|_| panic!("compiling {rel} to IR"));
    let ir = fs::read_to_string(&out).expect("emitted IR is readable");
    let _ = fs::remove_file(&out);
    ir
}

/// The lines of `ir` holding a **call** to `symbol`.
///
/// The `call ` test is what separates a call site from the `declare` line the
/// module also carries — and it is a substring test rather than a prefix one
/// because a call that answers a value binds it first
/// (`%prefetch.llc = tail call i64 @__axle_llc_bytes()`).
fn calls<'a>(ir: &'a str, symbol: &str) -> Vec<&'a str> {
    ir.lines()
        .map(str::trim)
        .filter(|l| l.contains(symbol) && l.contains("call "))
        .collect()
}

/// A gather receives the hint.
#[test]
fn test_gather_prefetch_emits_the_intrinsic_on_a_scattered_read() {
    let ir = optimised_ir(HINTED);
    assert!(
        !calls(&ir, PREFETCH_CALL).is_empty(),
        "no `{PREFETCH_CALL}` in the optimised IR of {HINTED} — the recognised \
         shape stopped being recognised, or the hint stopped being emitted"
    );
}

/// The hint travels with its size test, and the test does not travel with the
/// hint into the loop body.
///
/// The second half is the one worth asserting on IR. A guard evaluated per
/// iteration is a call and a compare the measurement never paid for, and a
/// binary carrying it still answers correctly — so nothing but the IR says the
/// `memory(none)` declaration is still doing its work. (Removing `speculatable`
/// alone does *not* redden this: the call is emitted before the branch it
/// feeds, so it is already unconditional and `memory(none)` is what lets LICM
/// lift it out of the loop. Checked, rather than assumed, by removing each.)
#[test]
fn test_gather_prefetch_guards_the_hint_and_hoists_the_guard() {
    let ir = optimised_ir(HINTED);
    let queries = calls(&ir, LLC_CALL);
    assert!(
        !queries.is_empty(),
        "no `{LLC_CALL}` in the optimised IR of {HINTED} — the hint is emitted \
         unguarded, which is the measured regression on every table that fits \
         in cache"
    );

    // The discriminator, and it does not depend on how far LLVM unrolled: an
    // un-hoisted guard sits in the very block that branches on it, and a
    // hoisted one sits in the preheader while only the branch stays behind.
    for block in blocks(&ir) {
        let asks_here = block.iter().filter(|l| l.contains(LLC_CALL)).count();
        let branches_here = block.iter().filter(|l| l.contains(HINT_BLOCK)).count();
        assert!(
            asks_here == 0 || branches_here == 0,
            "the host cache query sits in the block that branches on it — LICM \
             lifts it to the preheader only while the symbol keeps \
             `memory(none)`, so finding the two together means that attribute \
             was lost:\n{}",
            block.join("\n")
        );
    }
}

/// Split textual IR into basic blocks. A block opens at a `label:` line and at
/// each function header, and runs to the next opener.
fn blocks(ir: &str) -> Vec<Vec<&str>> {
    let mut out: Vec<Vec<&str>> = Vec::new();
    for line in ir.lines().map(str::trim) {
        let is_label = line
            .split_whitespace()
            .next()
            .is_some_and(|w| w.ends_with(':') && !w.starts_with(';'));
        if out.is_empty() || is_label || line.ends_with('{') {
            out.push(Vec::new());
        }
        if let Some(block) = out.last_mut() {
            block.push(line);
        }
    }
    out
}

/// A shape the pass refuses gets nothing. Three loops, none recognised: an
/// affine walk the hardware already prefetches, a scatter with no sequence to
/// look ahead in, and a chain no level of which walks in step.
#[test]
fn test_gather_prefetch_emits_nothing_for_a_refused_shape() {
    let ir = optimised_ir(REFUSED);
    let hints = calls(&ir, PREFETCH_CALL);
    assert!(
        hints.is_empty(),
        "{REFUSED} received {} hint(s) — a widened recognition costs an \
         instruction per iteration on the path where it does not pay: {hints:?}",
        hints.len()
    );
}

/// Compile a sample to a binary at `-O2` and answer its exit code with
/// `AXLE_LLC_BYTES` set to `llc_bytes`.
fn exit_with_llc(rel: &str, tag: &str, llc_bytes: i64) -> Option<i32> {
    let (src, path) = sample(rel);
    // A real extension on Windows: the linker infers the image kind from it.
    let exe = ScratchExe::new(scratch_path(tag, if cfg!(windows) { "exe" } else { "bin" }));
    let opts = PipelineOptions {
        opt_level: OptLevel::O2,
        ..Default::default()
    };
    compile_to_binary_with_opts(
        &src,
        &path.to_string_lossy(),
        &exe.path().to_string_lossy(),
        opts,
    )
    .unwrap_or_else(|_| panic!("compiling {rel} to a binary"));
    Command::new(exe.path())
        .env(runtime_env::LLC_BYTES_ENV, llc_bytes.to_string())
        .output()
        .expect("the sample binary runs")
        .status
        .code()
}

/// Both sides of the size test produce the same answer.
///
/// The override is what makes this a test rather than a coincidence: the guard
/// compares the table's extent against the host's last-level cache, so on an
/// unforced run exactly one of the two paths executes and which one depends on
/// the machine. Forcing a byte makes the hint fire on every iteration; forcing
/// a terabyte makes it fire on none.
#[test]
fn test_gather_prefetch_answers_the_same_on_both_sides_of_its_guard() {
    const ALWAYS: i64 = 1;
    const NEVER: i64 = 1 << 40;

    assert_eq!(
        exit_with_llc(HINTED, "gp_always", ALWAYS),
        Some(42),
        "the hinted gather answered differently with the hint firing on every \
         iteration — a prefetch must move a cache line and nothing else"
    );
    assert_eq!(
        exit_with_llc(HINTED, "gp_never", NEVER),
        Some(42),
        "the hinted gather answered differently with the hint suppressed"
    );
}

/// The hint's address carries **no** `inbounds`, and the real access still does.
///
/// This is the miscompile tripwire, and it is asserted here because the corpus
/// gate that would otherwise catch a bare GEP
/// (`axle_codegen`'s `test_compile_pass_corpus_emits_only_inbounds_geps_…`)
/// *exempts* this one by label — an exemption that would silently swallow
/// the regression it was written around.
///
/// The index reaching the hint came out of the program's own data. In a correct
/// program it is in range; in one about to trap on a bad index it is not, and
/// the hint reaches it `PREFETCH_DISTANCE` iterations before the real access
/// does. Under `inbounds` LLVM may assume the index is valid and fold against
/// that assumption — including deleting the bounds check the real access still
/// needs. A clean trap becomes a wrong read, early.
#[test]
fn test_gather_prefetch_address_makes_no_claim_it_cannot_keep() {
    let ir = optimised_ir(HINTED);
    let hint_geps: Vec<&str> = ir
        .lines()
        .map(str::trim)
        .filter(|l| l.contains("getelementptr") && l.contains("%prefetch.idx"))
        .collect();
    assert!(
        !hint_geps.is_empty(),
        "no hint address in the optimised IR of {HINTED} — the exemption in the \
         corpus `inbounds` gate now covers nothing, and this assertion has \
         stopped being about anything"
    );
    for gep in &hint_geps {
        assert!(
            !gep.contains("inbounds"),
            "a prefetch's address claims `inbounds`: {gep}\nThe index came from \
             the program's own data, so the claim lets LLVM fold the *real* \
             access's bounds check against an assumption only the hint made"
        );
    }

    // The other half, or the assertion above would also pass on a build that
    // dropped `inbounds` everywhere.
    let real_geps = ir
        .lines()
        .filter(|l| l.contains("getelementptr") && l.contains("inbounds"))
        .count();
    assert!(
        real_geps > 0,
        "no `inbounds` GEP at all in {HINTED} — the addressing modes stopped \
         being distinguishable, so the assertion above proves nothing"
    );
}

/// The two samples whose gather the loop body reaches only under a guard.
const GUARDED_OFFSET: &str = "optimize/gather_prefetch_guarded_gather_stays_in_range.axle";
const GUARDED_DIVIDE: &str = "optimize/gather_prefetch_conditional_gather_traps_on_nothing.axle";
const DECLARED_IN_LOOP: &str = "optimize/gather_prefetch_buffer_declared_in_the_loop.axle";

/// Compile `rel` at `opt` and answer its exit code with `AXLE_LLC_BYTES` forced
/// to `llc_bytes`.
///
/// The level is a parameter because the property below is a **differential**
/// between the floor and a level that runs the transform, and `-O0` is the only
/// configuration in which the hint provably did not participate.
fn exit_at(rel: &str, tag: &str, opt: OptLevel, llc_bytes: i64) -> Option<i32> {
    let (src, path) = sample(rel);
    let exe = ScratchExe::new(scratch_path(tag, if cfg!(windows) { "exe" } else { "bin" }));
    let opts = PipelineOptions {
        opt_level: opt,
        ..Default::default()
    };
    compile_to_binary_with_opts(
        &src,
        &path.to_string_lossy(),
        &exe.path().to_string_lossy(),
        opts,
    )
    .unwrap_or_else(|_| panic!("compiling {rel} to a binary at {opt:?}"));
    Command::new(exe.path())
        .env(runtime_env::LLC_BYTES_ENV, llc_bytes.to_string())
        .output()
        .expect("the sample binary runs")
        .status
        .code()
}

/// The hint fires on every iteration. Anything below the smallest real cache
/// works; one byte is unambiguous.
const HINT_ALWAYS: i64 = 1;

/// A gather guarded so its index cannot go negative keeps that property under
/// the hint.
///
/// # What breaks it
///
/// The lookahead is `affine + D`, and the pass clamps it with a comparison it
/// stamps [`ScalarSignedness::Unsigned`] — the single instruction that is meant
/// to reject a negative lookahead and an overlarge one alike. That stamp is
/// what licenses the minted read's `BoundsCheckPolicy::Elided`. If the
/// comparison reaching codegen is signed, a negative lookahead passes it, the
/// ternary yields the negative value, and an unguarded read takes it —
/// addressing *below* the index array by as many elements as the offset is
/// wide.
///
/// Asserted as behaviour rather than as IR text because the property is "the
/// read stays inside the buffer", and every spelling of the clamp that holds it
/// should pass.
#[test]
fn test_gather_prefetch_keeps_a_guarded_gather_inside_its_buffer() {
    assert_eq!(
        exit_at(GUARDED_OFFSET, "gp_off_hi", OptLevel::O2, HINT_ALWAYS),
        Some(42),
        "the guarded-offset gather did not answer 42 with the hint firing on \
         every iteration — the lookahead reached the minted read at an index \
         the program's own guard exists to keep it away from"
    );
}

/// The floor and the default answer the same thing on the shape above.
///
/// `-O0` runs no HIR transform, so it is the one configuration in which the
/// hint provably did not participate. A difference here is the
/// [`PassTier::Optimise`](axle_sema_kernel::pass::PassTier::Optimise) claim
/// failing: an optional pass changed observable behaviour.
///
/// `opt_floor_equivalence` runs this comparison over the whole corpus and
/// cannot see it, because it runs each binary with no `AXLE_LLC_BYTES` — so
/// every gather whose table fits the runner's cache takes the suppressed path
/// at both levels and the two agree by not exercising the feature.
#[test]
fn test_gather_prefetch_answers_the_same_at_the_floor_as_at_the_default() {
    let floor = exit_at(GUARDED_OFFSET, "gp_off_o0", OptLevel::O0, HINT_ALWAYS);
    let default = exit_at(GUARDED_OFFSET, "gp_off_o1", OptLevel::O1, HINT_ALWAYS);
    assert_eq!(
        floor,
        Some(42),
        "the floor itself does not answer 42 — this sample stopped being about \
         the transform"
    );
    assert_eq!(
        default, floor,
        "the guarded-offset gather answers {default:?} at the default level and \
         {floor:?} at the floor. An optional transform changed observable \
         behaviour, which is the one thing `PassTier::Optimise` claims it cannot"
    );
}

/// A gather the body reaches only under a guard has its index evaluated only
/// where the guard allows.
///
/// The pass admits a division into the expression it re-materialises, reasoning
/// that "a re-emitted divide traps on exactly the operands the original would".
/// That holds for a gather the body reaches unconditionally. The search walks
/// the whole body — nested blocks included — while the hint is prepended to it,
/// so a guarded gather has its divisor evaluated on the path the guard was
/// there to keep it off, and a program that never divides by zero traps.
#[test]
fn test_gather_prefetch_evaluates_no_index_the_body_would_not_have() {
    assert_eq!(
        exit_at(GUARDED_DIVIDE, "gp_div_hi", OptLevel::O2, HINT_ALWAYS),
        Some(42),
        "the conditional gather trapped with the hint firing on every \
         iteration — the hint evaluated an index expression on a path the \
         program's own guard keeps it off"
    );
}

/// Every gather sample answers the same at the floor as at the default, **with
/// the hint forced on**.
///
/// This is the non-vacuity half, and without it the corpus-wide
/// `opt_floor_equivalence` says nothing about this feature. That harness runs
/// each binary with no `AXLE_LLC_BYTES`, so the size test compares the sample's
/// table against the runner's real cache — and every gather sample here is far
/// smaller than any last-level cache, by necessity: a sample that allocated
/// enough to exceed one would be unfit for a corpus that compiles and runs on
/// every push. So the unforced comparison takes the *suppressed* path at both
/// levels and the two agree by never exercising the transform.
///
/// Forcing the threshold to one byte is what makes the comparison mean
/// something: the hint fires on every iteration at both levels, and the answer
/// still has to match. `PassTier::Optimise` claims exactly this, and nothing
/// else in the tree checks it for `gather_prefetch`.
#[test]
fn test_gather_prefetch_every_sample_answers_the_same_at_both_levels_when_hinted() {
    for (rel, tag) in [
        (HINTED, "gp_all_hint"),
        (REFUSED, "gp_all_ref"),
        (GUARDED_OFFSET, "gp_all_off"),
        (GUARDED_DIVIDE, "gp_all_div"),
        (DECLARED_IN_LOOP, "gp_all_decl"),
    ] {
        let floor = exit_at(rel, &format!("{tag}_o0"), OptLevel::O0, HINT_ALWAYS);
        let default = exit_at(rel, &format!("{tag}_o1"), OptLevel::O1, HINT_ALWAYS);
        let opt = exit_at(rel, &format!("{tag}_o2"), OptLevel::O2, HINT_ALWAYS);
        assert_eq!(
            floor,
            Some(42),
            "{rel} does not answer 42 at the floor — it stopped being a sample \
             about the transform before it could say anything about it"
        );
        assert_eq!(
            default, floor,
            "{rel} answers {default:?} at the default level and {floor:?} at the \
             floor, with the hint forced on"
        );
        assert_eq!(
            opt, floor,
            "{rel} answers {opt:?} at -O2 and {floor:?} at the floor, with the \
             hint forced on"
        );
    }
}
