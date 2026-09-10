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
//! under `crates/axle_fuzz/fuzz_targets/` (requires nightly +
//! libfuzzer-sys, currently broken on this Windows host).

use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Once;
use std::time::{Duration, Instant};
use std::{env, fs, process, str};

use inkwell::context::{self, Context};

use axle_codegen::hir_codegen;
use axle_parser::Parser;
use axle_sema::AnalyzeOptions;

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

thread_local! {
    /// Reuse one LLVM `Context` across iterations — `Context::create`
    /// itself is cheap, but every codegen module interned into a
    /// fresh context leaks ~tens of MB/min over a long fuzz session
    /// (LLVM's per-context type/constant arenas don't reclaim).
    static LLVM_CTX: context::Context = Context::create();
}

/// LLVM target backends register once per process; subsequent
/// iterations no-op through the [`Once`].
static LLVM_TARGETS_READY: Once = Once::new();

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
        let kind = xorshift(state) % 6;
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
            _ => unreachable!(),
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
/// panic or a `module.verify()` rejection — both are real fuzz
/// signals.
fn run_one(input: &[u8]) -> Result<(), String> {
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| -> Option<String> {
        let src = str::from_utf8(input).ok()?;
        let tokens = axle_lexer::tokenize(src).ok()?;
        let program = Parser::new(tokens).parse_program().ok()?;
        let meta = common::merged_stdlib_metadata();
        let opts = AnalyzeOptions::with_stdlib(meta);
        let hir = axle_sema::analyze_with_opts(&program, opts).ok()?;
        // Sema-clean — exercise codegen + verify.
        LLVM_TARGETS_READY.call_once(axle_codegen::ensure_llvm_targets_initialized);
        LLVM_CTX.with(|context| {
            let module = hir_codegen::compile_hir_to_module_with_meta(
                &hir,
                context,
                "intensive_fuzz",
                meta,
            )
            .ok()?;
            module.verify().err().map(|e| {
                // Inkwell's `LLVMString::{Display,ToString}` impl
                // formats via `{:?}` of the underlying `CStr` —
                // newlines become `\n`, the whole payload gets
                // quoted. Route through `CStr::to_string_lossy` to
                // hand the formatter a real `&str` so the verifier
                // message reads as multi-line text rather than one
                // escaped blob.
                format!(
                    "module.verify() rejected codegen output:\n{}\nIR:\n{}",
                    e.to_string_lossy(),
                    module.print_to_string().to_string_lossy(),
                )
            })
        })
    }));
    match outcome {
        Ok(None) => Ok(()),
        Ok(Some(verify_msg)) => Err(format!("VERIFY FAILURE: {}", verify_msg)),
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

fn main() {
    let budget = env::var("FUZZ_BUDGET_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_BUDGET_SECS);
    let seed = env::var("FUZZ_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0xCAFE_BABE_DEAD_BEEF_u64);

    let corpus = load_corpus();
    eprintln!(
        "intensive_fuzz: budget {}s, seed {:#018x}, corpus {} samples",
        budget,
        seed,
        corpus.len(),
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
