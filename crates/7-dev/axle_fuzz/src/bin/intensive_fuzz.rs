//! Stable-toolchain intensive fuzz driver — no libfuzzer-sys, no sancov,
//! no ASan. Runs on plain `cargo run --release -p axle-fuzz --bin
//! intensive_fuzz` so the harness is reachable on Windows hosts that
//! don't have the LLVM clang_rt libs.
//!
//! Loop:
//!   1. Pick a random seed from `corpus/fuzz_codegen/`.
//!   2. Apply 0–8 random mutations (byte flip / insert / delete / dup
//!      block). Always within the seed's UTF-8 boundaries when
//!      possible — otherwise the lexer's utf8 gate eats the input
//!      immediately and the mutation is wasted.
//!   3. Drive the full pipeline `lex → parse → sema → codegen → verify`.
//!   4. Catch panics; on a hit, print the offending input + the panic
//!      payload and continue (with a budget cap so a regression
//!      doesn't flood the output).
//!
//! No coverage guidance — the seed corpus already covers the
//! interesting shapes; mutation density is what catches the residual
//! panics. For coverage-guided fuzzing, use `cargo +nightly fuzz run`
//! under `crates/7-dev/axle_fuzz/fuzz_targets/` (requires nightly +
//! libfuzzer-sys, currently broken on this Windows host).

use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Once;
use std::time::{Duration, Instant};
use std::{env, fs, process, str};

use axle_common::target::Target;
use axle_parser::Parser;

use axle_sema::AnalyzeOptions;

use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_lowering::{CodegenOptions, ProgramLowering};

// Reuse the merged-stdlib-metadata helper the nightly fuzz_targets
// share — single source of truth for `StdlibMetadata::decode` + the
// runtime-metadata splice. The `#[path]` form keeps both consumers
// in lock-step without giving axle-fuzz a real lib target (which
// would interfere with the `cargo-fuzz = true` package metadata).
#[path = "../../fuzz_targets/common.rs"]
mod common;

const DEFAULT_BUDGET_SECS: u64 = 60;
const MAX_REPORTED_FAILURES: usize = 32;
const MUTATION_MAX_PER_SAMPLE: u32 = 8;

/// Where the input being run is written before it runs. A parser that overflows
/// its stack aborts the process, which no handler sees, so the file is the only
/// record of what killed the run.
const LAST_INPUT_PATH: &str = "intensive_fuzz.last";

thread_local! {
    /// Reuse one LLVM `Context` across iterations — opening one is cheap, but
    /// every codegen module interned into a fresh context leaks over a long
    /// fuzz session (LLVM's per-context type/constant arenas don't reclaim).
    static LLVM_CTX: Context = Context::new();
}

/// LLVM target backends register once per process; subsequent
/// iterations no-op through the [`Once`].
static LLVM_TARGETS_READY: Once = Once::new();

/// Openers that deepen the tree, each repeated many times by the `nest` mutation.
///
/// A byte-level mutation never produces structured depth, so the parser's bounds on
/// how deep a tree may grow (blocks, `else if` ladders, `defer` chains, generic
/// arguments, operator and call chains) need a mutation of their own. An overflow
/// aborts the process rather than panicking, which is why each input is written
/// to [`LAST_INPUT_PATH`] before it runs.
const NEST_OPENERS: &[&[u8]] = &[
    b"{ ",
    b"(",
    b"[",
    b"if (true) { ",
    b"else if (true) { ",
    b"defer ",
    b"Box<",
    b"1 + ",
    b".m()",
    b"() => ",
    b"match 1 { _ => { ",
];

/// The fewest and the most times one opener is repeated: enough to pass every bound
/// the parser keeps, short enough to leave room in the sample.
const NEST_REPEAT_RANGE: (usize, usize) = (8, 200);

fn xorshift(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

fn pick<'a, T>(state: &mut u64, items: &'a [T]) -> &'a T {
    let i = (xorshift(state) as usize) % items.len();
    &items[i]
}

fn mutate(state: &mut u64, src: &[u8]) -> Vec<u8> {
    let mut out = src.to_vec();
    if out.is_empty() {
        out.push(b' ');
    }
    let nmuts = (xorshift(state) as u32) % (MUTATION_MAX_PER_SAMPLE + 1);
    for _ in 0..nmuts {
        let kind = xorshift(state) % 7;
        let pos = (xorshift(state) as usize) % out.len();
        match kind {
            0 => out[pos] = out[pos].wrapping_add(1),
            1 => out[pos] = (xorshift(state) & 0x7f) as u8,
            2 => out.insert(pos, (xorshift(state) & 0x7f) as u8),
            3 => {
                if out.len() > 1 {
                    out.remove(pos);
                }
            }
            4 => {
                let chunk = b"fn main() : void { ";
                out.splice(pos..pos, chunk.iter().copied());
            }
            5 => {
                let chunk = b" return; }";
                out.splice(pos..pos, chunk.iter().copied());
            }
            // `kind` is below seven, so this arm is the one that stays: a deep
            // nesting of one opener.
            _ => {
                let (fewest, most) = NEST_REPEAT_RANGE;
                let opener = pick(state, NEST_OPENERS);
                let repeats = fewest + (xorshift(state) as usize) % (most - fewest + 1);
                out.splice(pos..pos, opener.repeat(repeats));
            }
        }
        if out.len() > 8192 {
            out.truncate(8192);
        }
    }
    out
}

fn corpus_dir() -> PathBuf {
    let manifest = env!("CARGO_MANIFEST_DIR");
    PathBuf::from(manifest).join("corpus").join("fuzz_codegen")
}

fn load_corpus() -> Vec<Vec<u8>> {
    let dir = corpus_dir();
    let mut out = Vec::new();
    let entries = match fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) => {
            eprintln!(
                "intensive_fuzz: corpus dir {} unreadable: {} — run `bash seed_corpus.sh` first",
                dir.display(),
                e
            );
            process::exit(2);
        }
    };
    for entry in entries.flatten() {
        if let Ok(bytes) = fs::read(entry.path()) {
            out.push(bytes);
        }
    }
    if out.is_empty() {
        eprintln!(
            "intensive_fuzz: corpus dir {} is empty — run `bash seed_corpus.sh` first",
            dir.display()
        );
        process::exit(2);
    }
    out
}

/// Drive the front + middle + back through one mutated input.
/// Returns `Ok(())` for a clean pipeline pass (or any expected
/// early-exit at the lex / parse / sema gates), and `Err(msg)` for a
/// panic, a codegen refusal of a sema-clean program, or a `module.verify()`
/// rejection — each is a real fuzz signal.
fn run_one(input: &[u8]) -> Result<(), String> {
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| -> Option<String> {
        let src = str::from_utf8(input).ok()?;
        let tokens = axle_lexer::tokenize(src).ok()?;
        let program = Parser::new(tokens).parse_program().ok()?;
        let meta = common::merged_stdlib_metadata();
        let opts = AnalyzeOptions::with_stdlib(meta);
        let hir = axle_sema::analyze_with_opts(&program, opts).ok()?;
        // Sema-clean — exercise codegen + verify.
        LLVM_TARGETS_READY
            .call_once(|| axle_codegen::ensure_backends_for(Target::host().triple()));
        LLVM_CTX.with(|context| {
            // A sema-clean program codegen refuses is the finding this harness
            // exists for: `axle check` accepted it, and the first build would
            // report an internal error for source that checked clean.
            let lowering = ProgramLowering {
                hir: &hir,
                module_name: "intensive_fuzz",
                metadata: meta,
                options: CodegenOptions::default(),
            };
            let module = match lowering.lower(context) {
                Ok(module) => module,
                Err(error) => {
                    return Some(format!("codegen refused a sema-clean program: {error:?}"));
                }
            };
            module.verify().err().map(|e| {
                format!(
                    "module.verify() rejected codegen output:\n{}\nIR:\n{}",
                    e,
                    module.ir_text(),
                )
            })
        })
    }));
    match outcome {
        Ok(None) => Ok(()),
        Ok(Some(finding)) => Err(format!("CODEGEN FINDING: {}", finding)),
        Err(payload) => {
            // `catch_unwind` returns `Box<dyn Any + Send>` — the
            // stdlib's `panic!` macros stash either a `&'static str`
            // or a `String`; everything else falls through to a
            // sentinel so we never lose the failure signal.
            let msg = payload
                .downcast_ref::<&'static str>()
                .map(|s| (*s).to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "<non-string panic payload>".to_string());
            Err(format!("PANIC: {}", msg))
        }
    }
}

/// Reads a numeric knob from the environment. A variable that is set but does
/// not parse ends the run with status 2: a silent default would report a run
/// as the requested seed or budget when it was not.
fn env_number<T: str::FromStr>(name: &str, default: T) -> T {
    let Ok(raw) = env::var(name) else {
        return default;
    };
    match raw.parse() {
        Ok(value) => value,
        Err(_) => {
            eprintln!("intensive_fuzz: {name}=`{raw}` is not a valid number");
            process::exit(2);
        }
    }
}

fn main() {
    let budget = env_number("FUZZ_BUDGET_SECS", DEFAULT_BUDGET_SECS);
    let seed = env_number("FUZZ_SEED", 0xCAFE_BABE_DEAD_BEEF_u64);

    let corpus = load_corpus();
    eprintln!(
        "intensive_fuzz: budget {}s, seed {:#018x}, corpus {} samples; the input being run is in {}",
        budget,
        seed,
        corpus.len(),
        LAST_INPUT_PATH,
    );

    let mut state = seed;
    let mut iters: u64 = 0;
    let mut reached: u64 = 0;
    let mut failures: Vec<(Vec<u8>, String)> = Vec::new();
    let start = Instant::now();
    let deadline = Duration::from_secs(budget);

    while start.elapsed() < deadline {
        iters += 1;
        let seed_input = pick(&mut state, &corpus);
        let mutated = mutate(&mut state, seed_input);
        // Track whether we got to a non-utf8 reject; not strictly
        // needed but helps confirm the harness is actually pumping
        // bytes through the pipeline.
        if str::from_utf8(&mutated).is_ok() {
            reached += 1;
        }
        // Best effort: a fuzzer that cannot write its scratch file still fuzzes.
        let _ = std::fs::write(LAST_INPUT_PATH, &mutated);
        if let Err(msg) = run_one(&mutated) {
            if failures.len() < MAX_REPORTED_FAILURES {
                failures.push((mutated, msg));
            }
        }
        if iters % 5_000 == 0 {
            eprintln!(
                "  {:>7} iters, {:>7} utf8-clean, {:>5}s elapsed, {} failures captured",
                iters,
                reached,
                start.elapsed().as_secs(),
                failures.len(),
            );
        }
    }

    eprintln!(
        "\nintensive_fuzz: {} iters in {}s ({:.0} iter/s), {} unique failures captured (cap {})",
        iters,
        start.elapsed().as_secs(),
        iters as f64 / start.elapsed().as_secs_f64(),
        failures.len(),
        MAX_REPORTED_FAILURES,
    );
    for (i, (input, msg)) in failures.iter().enumerate() {
        eprintln!("\n=== failure #{} ===", i + 1);
        eprintln!("{}", msg);
        match str::from_utf8(input) {
            Ok(s) => {
                let snippet: String = s.chars().take(400).collect();
                eprintln!("input ({} bytes utf8):\n{}", input.len(), snippet);
            }
            Err(_) => {
                eprintln!(
                    "input ({} bytes, non-utf8): {:02x?}",
                    input.len(),
                    &input[..input.len().min(64)]
                );
            }
        }
    }
    if !failures.is_empty() {
        process::exit(1);
    }
}
