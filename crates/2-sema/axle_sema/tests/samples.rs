//! Test semantic analyzer on all sample files from /tests/samples/
//!
//! `compile_pass/*` must analyze cleanly; `compile_fail/*` must be
//! rejected somewhere in lex / parse / sema. On top of that bare
//! `is_err()` contract, a `compile_fail` sample may pin the *exact*
//! diagnostic it expects with an `// EXPECT_ERROR:` header, so a
//! refactor that keeps the sample failing but flips it to a different
//! code (the "right wall, wrong door" drift) reddens here — at the
//! fast sema level, without the LLVM + link round-trip the CLI
//! integration harness needs.
//!
//! # Accepted `EXPECT_ERROR` header format
//!
//! The header lives in the leading comment block of the sample (the
//! scan stops at the first line that is neither blank nor a `//`
//! comment, mirroring the CLI harness in
//! `crates/6-tools/axle_cli/tests/integration/support.rs`):
//!
//! ```text
//! // EXPECT_ERROR: E0506
//! // EXPECT_ERROR: LEX
//! // EXPECT_ERROR: PARSE
//! // EXPECT_ERROR: E0504, E0506      (several codes on one line)
//! // EXPECT_ERROR: E0504             (or one per line, repeated)
//! // EXPECT_ERROR: E0506
//! ```
//!
//! Each header line carries one or more codes separated by commas
//! and/or whitespace. All codes from all `EXPECT_ERROR` lines are
//! gathered into one expected set. A sample matches when the produced
//! outcome carries **at least one** of the expected codes — the same
//! `any` semantics the CLI harness uses, so the two stay in lock-step.
//!
//! Recognised codes:
//! - `LEX`   — matches a lexer failure (any message),
//! - `PARSE` — matches a parser failure (any message),
//! - `E0NNN` — matches a sema diagnostic whose `code` formats to `E0NNN`.
//!
//! A `compile_fail` sample **without** any `EXPECT_ERROR` header keeps
//! the historical behaviour: it only has to fail somewhere (`is_err()`).

use std::fs;
use std::path::PathBuf;

fn get_samples_dir() -> PathBuf {
    // A crate lives three deep — `crates/<subsystem>/<crate>` (e.g.
    // `crates/2-sema/axle_sema`) — so three `.parent()` hops reach the
    // workspace root before joining `tests/samples`. Two hops land on
    // `crates/`, whose `tests/samples` does not exist: the runner would then
    // find zero samples and pass vacuously.
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crate dir has a subsystem parent")
        .parent()
        .expect("subsystem dir has a crates parent")
        .parent()
        .expect("crates dir has a workspace-root parent")
        .join("tests/samples")
}

fn collect_samples_recursive(dir: &PathBuf, samples: &mut Vec<(String, PathBuf)>, base: &PathBuf) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.is_file() && path.extension().map(|ext| ext == "axle").unwrap_or(false) {
                let relative = path
                    .strip_prefix(base)
                    .expect("Failed to strip prefix")
                    .to_string_lossy()
                    .to_string();
                samples.push((relative, path));
            } else if path.is_dir() {
                collect_samples_recursive(&path, samples, base);
            }
        }
    }
}

fn collect_samples() -> Vec<(String, PathBuf)> {
    let samples_dir = get_samples_dir();
    let mut samples = vec![];

    // A missing directory means the path resolution is wrong (e.g. the crate
    // depth changed): fail loudly rather than return zero samples and let the
    // suite pass vacuously — an empty CONV-034 corpus certifies nothing.
    assert!(
        samples_dir.exists(),
        "samples directory {samples_dir:?} does not exist — the runner would \
         otherwise test zero samples and pass vacuously (CONV-034)"
    );

    collect_samples_recursive(&samples_dir, &mut samples, &samples_dir);
    samples.sort_by(|a, b| a.0.cmp(&b.0));
    // The corpus is never empty: an empty result means the walk found no
    // `.axle` under an existing directory (a wrong base), which would again
    // certify nothing. Fail rather than pass on zero samples (CONV-034).
    assert!(
        !samples.is_empty(),
        "no `.axle` samples found under {samples_dir:?} — the CONV-034 corpus \
         must not be empty"
    );
    samples
}

/// The stage that rejected a `compile_fail` sample, carrying enough
/// information to match it against an `EXPECT_ERROR` header. `Sema`
/// keeps the produced codes (already formatted as `E0NNN`) so an
/// expected `E0NNN` can be checked by exact code, not just presence.
enum FailStage {
    Lexer,
    Parser,
    Sema(Vec<String>),
}

/// Parse every `// EXPECT_ERROR:` header from a sample's leading
/// comment block into the set of expected codes. Codes may be split
/// across several header lines and/or comma/whitespace-separated on a
/// single line; an empty result means the sample carries no header and
/// falls back to the bare `is_err()` contract.
///
/// The scan stops at the first line that is neither blank nor a `//`
/// comment, matching the CLI harness so both read the same headers.
fn parse_expect_error(source: &str) -> Vec<String> {
    let mut codes = vec![];
    for line in source.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("// EXPECT_ERROR:") {
            for code in rest.split([',', ' ', '\t']) {
                let code = code.trim();
                if !code.is_empty() {
                    codes.push(code.to_string());
                }
            }
        } else if !(trimmed.is_empty() || trimmed.starts_with("//")) {
            break;
        }
    }
    codes
}

/// Does the rejecting stage satisfy at least one of the expected
/// codes? `LEX` / `PARSE` accept any lexer / parser failure; an
/// `E0NNN` code requires a sema diagnostic carrying that exact code.
///
/// A front-end expectation (`LEX` / `PARSE`) is additionally satisfied
/// by a sema rejection: this single-file harness runs only
/// lexer → parser → `analyze_with_opts`, not the multi-file
/// `axle_project` layer, so a sample whose canonical front-end rejection
/// lives in the project layer (e.g. `pub use`, rejected at parse by the
/// CLI) instead surfaces here as a sema diagnostic. The CLI integration
/// harness adjudicates the exact front-end stage; here it is enough that
/// the sample still fails. Exact `E0NNN` pins remain strict.
fn fail_stage_matches(stage: &FailStage, expected: &[String]) -> bool {
    expected.iter().any(|code| match (stage, code.as_str()) {
        (FailStage::Lexer, "LEX") => true,
        (FailStage::Parser, "PARSE") => true,
        (FailStage::Sema(_), "LEX" | "PARSE") => true,
        (FailStage::Sema(codes), want) => codes.iter().any(|c| c == want),
        _ => false,
    })
}

/// Short, scannable summary of a rejecting stage for the failure log
/// — the synthetic `LEX` / `PARSE` tokens for the front-end stages and
/// the actual produced codes for sema, so a mismatch line shows the
/// pinned code next to the code that was really produced.
fn describe_stage(stage: &FailStage) -> String {
    match stage {
        FailStage::Lexer => "LEX".to_string(),
        FailStage::Parser => "PARSE".to_string(),
        FailStage::Sema(codes) => format!("SEMA {:?}", codes),
    }
}

#[test]
fn test_sema_all_samples() {
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_lexer::tokenize;
    use axle_sema::{analyze_with_opts, AnalyzeOptions};

    let samples = collect_samples();
    // Load the real stdlib metadata once so samples that `import` a
    // stdlib class (File, AtomicI32, UnboundedChannel, …) hit
    // the synthesis path in `hir_builder::stdlib_class` and their
    // imported names resolve as types. Without this, the earlier
    // `analyze(...)` call produced an empty stdlib metadata and
    // every stdlib-class annotation surfaced `E0014 Undefined
    // type`.
    let mut stdlib_meta =
        StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA).expect("stdlib_meta.bin must decode");
    // Mirror the CLI's merge so sema tests see the runtime
    // exception roots (`Throwable` / `Exception` / `Error`,
    // defined in `runtime/lang.axle`) — user-declared exception
    // subclasses (`MyError extends Exception { ... }`) need
    // them resolvable at class-declaration time.
    if !axle_runtime::RUNTIME_METADATA.is_empty() {
        if let Ok(runtime) = StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA) {
            let mut modules = runtime.modules;
            modules.extend(std::mem::take(&mut stdlib_meta.modules));
            stdlib_meta.modules = modules;
        }
    }
    let mut passed = 0;
    let mut failed = vec![];

    println!(
        "\n========== SEMA: Testing {} samples ==========\n",
        samples.len()
    );

    for (name, path) in samples {
        // `compile_pass/*` must analyze cleanly; `compile_fail/*` must
        // produce at least one diagnostic in lex / parse / sema. Any
        // other folder (pending_features, problems, …) is skipped.
        let expect_pass = if name.starts_with("compile_pass") {
            true
        } else if name.starts_with("compile_fail") {
            false
        } else {
            continue;
        };

        let source = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                println!("✗ {} — IO error: {}", name, e);
                failed.push(name);
                continue;
            }
        };

        // `axle_parser::parse` (the CLI front-end entry) surfaces the
        // accumulated recovery errors, so a *recoverable* parse rejection —
        // e.g. the reserved postfix `!` — is seen here too. `parse_program`
        // alone returns `Ok` for those (it recovers and parks the error for
        // `take_errors`), which would let a `compile_fail` PARSE sample pass
        // as "analyzed cleanly".
        let outcome: Result<(), FailStage> = match tokenize(&source) {
            Err(_) => Err(FailStage::Lexer),
            Ok(tokens) => match axle_parser::parse(tokens) {
                Err(_) => Err(FailStage::Parser),
                Ok(program) => {
                    match analyze_with_opts(&program, AnalyzeOptions::with_stdlib(&stdlib_meta)) {
                        Ok(_) => Ok(()),
                        Err(errors) => Err(FailStage::Sema(
                            errors.iter().map(|e| format!("{}", e.code)).collect(),
                        )),
                    }
                }
            },
        };

        let expected_codes = parse_expect_error(&source);

        match (expect_pass, outcome) {
            (true, Ok(())) => {
                println!("✓ {}", name);
                passed += 1;
            }
            (true, Err(stage)) => {
                println!("✗ {} — {}", name, describe_stage(&stage));
                failed.push(name);
            }
            (false, Ok(())) => {
                println!("✗ {} — expected failure but analyzed cleanly", name);
                failed.push(name);
            }
            // `compile_fail` with an `EXPECT_ERROR` header: the bare
            // `is_err()` is no longer enough — the rejecting stage must
            // carry one of the pinned codes, or it is the "right wall,
            // wrong door" diagnostic drift this harness exists to catch.
            (false, Err(stage)) if !expected_codes.is_empty() => {
                if fail_stage_matches(&stage, &expected_codes) {
                    println!("✓ {} (failed with expected {:?})", name, expected_codes);
                    passed += 1;
                } else {
                    println!(
                        "✗ {} — expected {:?} but got {}",
                        name,
                        expected_codes,
                        describe_stage(&stage)
                    );
                    failed.push(name);
                }
            }
            // `compile_fail` with no header: historical behaviour — it
            // only has to fail somewhere.
            (false, Err(_)) => {
                println!("✓ {} (failed as expected)", name);
                passed += 1;
            }
        }
    }

    println!("\n========== SEMA SUMMARY ==========");
    println!("Passed: {}", passed);
    println!("Failed: {}", failed.len());
    if !failed.is_empty() {
        println!("\nFailed samples:");
        for f in &failed {
            println!("  - {}", f);
        }
    }
    println!("==================================\n");

    assert!(failed.is_empty(), "Sema tests failed for: {:?}", failed);
}

#[cfg(test)]
mod header_tests {
    use super::{fail_stage_matches, parse_expect_error, FailStage};

    #[test]
    fn test_parse_expect_error_single_code_returns_one() {
        let src = "// EXPECT_ERROR: E0506\nfn main() : void {}\n";
        assert_eq!(parse_expect_error(src), vec!["E0506".to_string()]);
    }

    #[test]
    fn test_parse_expect_error_synthetic_tokens_recognised() {
        assert_eq!(
            parse_expect_error("// EXPECT_ERROR: LEX\n"),
            vec!["LEX".to_string()]
        );
        assert_eq!(
            parse_expect_error("// EXPECT_ERROR: PARSE\n"),
            vec!["PARSE".to_string()]
        );
    }

    #[test]
    fn test_parse_expect_error_comma_separated_returns_all() {
        let src = "// EXPECT_ERROR: E0504, E0506\nfn main() : void {}\n";
        assert_eq!(
            parse_expect_error(src),
            vec!["E0504".to_string(), "E0506".to_string()]
        );
    }

    #[test]
    fn test_parse_expect_error_multiple_header_lines_returns_all() {
        let src = "// EXPECT_ERROR: E0504\n// EXPECT_ERROR: E0506\nfn main() : void {}\n";
        assert_eq!(
            parse_expect_error(src),
            vec!["E0504".to_string(), "E0506".to_string()]
        );
    }

    #[test]
    fn test_parse_expect_error_scan_stops_at_first_code_line() {
        // A header only counts inside the leading comment block; once a
        // real statement appears, later comments are not headers.
        let src = "fn main() : void {}\n// EXPECT_ERROR: E0506\n";
        assert!(parse_expect_error(src).is_empty());
    }

    #[test]
    fn test_parse_expect_error_no_header_returns_empty() {
        let src = "// just a description\nfn main() : void {}\n";
        assert!(parse_expect_error(src).is_empty());
    }

    #[test]
    fn test_fail_stage_matches_exact_sema_code() {
        let stage = FailStage::Sema(vec!["E0506".to_string()]);
        assert!(fail_stage_matches(&stage, &["E0506".to_string()]));
    }

    #[test]
    fn test_fail_stage_matches_any_of_several_expected() {
        // `any` semantics: one matching code is enough.
        let stage = FailStage::Sema(vec!["E0506".to_string()]);
        assert!(fail_stage_matches(
            &stage,
            &["E0504".to_string(), "E0506".to_string()]
        ));
    }

    #[test]
    fn test_fail_stage_matches_wrong_code_rejected() {
        // The "right wall, wrong door" case: it failed in sema, but
        // with a different code than pinned — must not match.
        let stage = FailStage::Sema(vec!["E0506".to_string()]);
        assert!(!fail_stage_matches(&stage, &["E0513".to_string()]));
    }

    #[test]
    fn test_fail_stage_matches_synthetic_lex_parse() {
        assert!(fail_stage_matches(&FailStage::Lexer, &["LEX".to_string()]));
        assert!(fail_stage_matches(
            &FailStage::Parser,
            &["PARSE".to_string()]
        ));
        // A sema E0NNN expectation is not satisfied by a front-end stop.
        assert!(!fail_stage_matches(
            &FailStage::Parser,
            &["E0506".to_string()]
        ));
    }
}
