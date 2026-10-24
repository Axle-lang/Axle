//! One property: **a diagnostic never depends on an optimisation.**
//!
//! # Why this is a contract and not a nicety
//!
//! Whether a program compiles is a statement about the program the user wrote.
//! If a diagnostic can appear or vanish because a rewrite ran, then the set of
//! accepted programs is a function of the configuration, and the language cannot
//! say "this compiles" without also saying "at which optimisation level". The
//! defect has a user-visible face: `PipelineConfig::for_lsp` runs a different
//! transform set from the CLI, so an editor and a build that disagree here
//! disagree about whether the file is legal.
//!
//! It is also the premise the whole tier model rests on. A pass is
//! [`PassTier::Optimise`](axle_sema_kernel::pass::PassTier::Optimise) only if
//! removing it changes no diagnostic; a classification asserted without this
//! harness is an opinion, and a wrong one produces a `-O0` that accepts or
//! rejects different programs than `-O1`.
//!
//! # What is compared
//!
//! Every sample of the CONV-034 corpus is analysed once with the full transform
//! set and once per transform with that transform disabled, and the two
//! diagnostic sets must be identical as **`(code, span)` pairs**. The span is in
//! the comparison on purpose: a rewrite that keeps a diagnostic but moves it
//! points the reader at a node they did not write, which is the same defect
//! wearing a milder face.
//!
//! # Direction of conservativity
//!
//! A difference reported here is not automatically a bug in the transform — it
//! may equally mean the transform is not optional and belongs in
//! [`PassTier::Lower`](axle_sema_kernel::pass::PassTier::Lower). What it is never
//! is nothing: the pair "mandatory pass" / "optional pass" is exactly what the
//! report decides, and until it runs neither answer has been earned.

mod support;

use std::fs;

use axle_hir::stdlib_metadata::StdlibMetadata;

use axle_sema::{analyze_recovering, AnalyzeOptions, Transform};
use axle_sema_kernel::pass::PassTier;

/// The transforms `-O0` leaves out — every one classified
/// [`PassTier::Optimise`], derived rather than listed so this harness and the
/// compiler cannot disagree about what the floor is.
fn optional_transforms() -> Vec<Transform> {
    Transform::ALL
        .into_iter()
        .filter(|t| t.tier() == PassTier::Optimise)
        .collect()
}

/// One diagnostic, reduced to what a caller of the compiler observes about it:
/// which error, pointing where.
type Diagnostic = (String, (u32, u32));

/// Analyse `source` with `disabled` turned off, and reduce the diagnostics to
/// the comparable form.
///
/// [`analyze_recovering`] rather than `analyze_with_opts`: it returns the
/// diagnostics on both outcomes, so a sample that compiles cleanly under one
/// configuration and not the other is compared rather than unwrapped.
fn diagnostics_of(
    source: &str,
    meta: &StdlibMetadata,
    disabled: &[Transform],
) -> Option<Vec<Diagnostic>> {
    let tokens = axle_lexer::tokenize(source).ok()?;
    let program = axle_parser::parse(tokens).ok()?;
    let opts = AnalyzeOptions::with_stdlib(meta).with_disabled_transforms(disabled);
    let (_hir, errors) = analyze_recovering(&program, opts);
    Some(
        errors
            .iter()
            .map(|e| (format!("{}", e.code), (e.span.start(), e.span.end())))
            .collect(),
    )
}

/// The corpus, paired with its source, skipping the samples the front end
/// rejects (a lexer or parser failure never reaches a transform, so it cannot
/// distinguish two transform configurations).
fn analysable_corpus(meta: &StdlibMetadata) -> Vec<(String, String, Vec<Diagnostic>)> {
    let mut corpus = Vec::new();
    for (name, path) in support::collect_samples() {
        if support::expect_pass(&name).is_none() {
            continue;
        }
        let Ok(source) = fs::read_to_string(&path) else {
            continue;
        };
        if let Some(baseline) = diagnostics_of(&source, meta, &[]) {
            corpus.push((name, source, baseline));
        }
    }
    assert!(
        !corpus.is_empty(),
        "no sample reached sema — this harness would compare nothing and pass \
         vacuously"
    );
    corpus
}

/// Disabling any single transform must leave every sample's diagnostics
/// unchanged.
///
/// **The attribution tool, not the gate.** It analyses the whole corpus once per
/// transform — fifteen sweeps over roughly thirteen hundred samples, minutes in a
/// debug build — which is the wrong price to pay on every `cargo test`. The gate is
/// [`test_dropping_every_optional_transform_changes_no_diagnostic`] below: that is the
/// configuration `-O0` actually ships, and it holds strictly more than this one.
/// Run this when the gate reddens and the question becomes *which* pass did it:
///
/// ```text
/// cargo test -p axle_sema --test transform_independence -- --ignored
/// ```
///
/// Over the optional transforms only. A mandatory one is not an answerable
/// question — `with_disabled_transforms` refuses it, because the program is not
/// correct without it.
#[test]
#[ignore = "attribution sweep over the whole corpus. The gate is the floor test."]
fn test_no_single_optional_transform_changes_a_diagnostic() {
    let meta = support::stdlib_metadata();
    let corpus = analysable_corpus(&meta);
    let mut differences = Vec::new();

    for transform in optional_transforms() {
        for (name, source, baseline) in &corpus {
            let without = diagnostics_of(source, &meta, &[transform])
                .expect("the sample reached sema with the full set, so it does without one pass");
            if &without != baseline {
                differences.push(format!(
                    "  {name} without `{}`:\n    with:    {baseline:?}\n    without: {without:?}",
                    transform.label()
                ));
            }
        }
    }

    assert!(
        differences.is_empty(),
        "a diagnostic depends on whether an optimisation ran, so the accepted-program \
         set is a function of the configuration. Each line is either a transform to move \
         out of the pre-check window or one to reclassify as mandatory:\n{}",
        differences.join("\n")
    );
}

/// And dropping **every optional transform at once** must too. **This is the
/// gate.**
///
/// Not implied by the per-transform sweep, in either direction: two rewrites can
/// each be individually invisible to the checks and jointly change what they see,
/// and one can mask another's effect so that neither shows alone. This is the
/// exact configuration `-O0` compiles at — the set comes from `Transform::tier`
/// rather than a list here, so this harness and the compiler cannot disagree
/// about what the floor is — and it is cheap enough to hold on every run.
#[test]
fn test_dropping_every_optional_transform_changes_no_diagnostic() {
    let meta = support::stdlib_metadata();
    let corpus = analysable_corpus(&meta);
    let floor = optional_transforms();
    let mut differences = Vec::new();

    for (name, source, baseline) in &corpus {
        let without = diagnostics_of(source, &meta, &floor)
            .expect("the sample reached sema with the full set, so it does at the floor");
        if &without != baseline {
            differences.push(format!(
                "  {name}:\n    with:    {baseline:?}\n    without: {without:?}"
            ));
        }
    }

    assert!(
        differences.is_empty(),
        "the transform floor accepts or rejects different programs than the full set:\n{}",
        differences.join("\n")
    );
}

/// And asking to leave a **mandatory** transform out is refused at the public
/// entry point, not honoured.
///
/// The premise the two guards above rest on. Without it a caller reaches the one
/// configuration in which no reading of the HIR is correct: `drop_insertion` sees
/// a surviving `HeapAlloc` and can call it escaped (a leak) or still owned (a
/// double-free), and there is no third answer.
#[test]
fn test_disabling_a_mandatory_transform_is_refused() {
    let meta = support::stdlib_metadata();
    let source = "fn main() : i32 {\n    return 0;\n}\n";
    assert_eq!(
        diagnostics_of(source, &meta, &[]),
        Some(Vec::new()),
        "the fixture must compile clean, or the refusals below prove nothing"
    );
    let mandatory: Vec<Transform> = Transform::ALL
        .into_iter()
        .filter(|t| t.is_mandatory())
        .collect();
    assert!(
        !mandatory.is_empty(),
        "no transform is classified mandatory, so this test asserts nothing"
    );
    for t in mandatory {
        let got = diagnostics_of(source, &meta, &[t]).expect("the fixture parses");
        assert!(
            got.iter().any(|(code, _)| code == "E0001"),
            "leaving `{}` out must be refused, got {got:?}",
            t.label()
        );
    }
}

/// The floor must actually leave something out, and must not leave out
/// everything.
///
/// Guards the gate above against the classification drifting to either extreme:
/// "all mandatory" would make it compare the full set with itself and report OK
/// forever, and "all optional" is a claim no evidence supports —
/// `escape_promote` alone carries the destructor of a heap-resident owned local.
#[test]
fn test_the_floor_is_a_strict_middle() {
    let optional = optional_transforms();
    assert!(
        !optional.is_empty(),
        "every transform is classified mandatory, so the floor gate compares the \
         full set against itself"
    );
    assert!(
        optional.len() < Transform::ALL.len(),
        "every transform is classified optional, which the behaviour differential \
         contradicts"
    );
}

/// The negative control: the comparison this harness rests on must be able to
/// see a difference at all.
///
/// Without it the two tests above are indistinguishable from a harness that
/// compares nothing — the exact failure the repo's doctrine names, where a gate
/// reports OK because it looks for nothing.
///
/// The LSP preset is the control because it is known to differ *somewhere*: it
/// changes the transform set (which the gate above proves inert on this corpus),
/// its `lets` propagation mode, the warning filter, and the entry-point requirement. This test
/// deliberately attributes nothing — it establishes only that the reduction to
/// `(code, span)` pairs can report a difference at all. That the difference
/// survives while the transform set is provably inert is itself the reading: the
/// editor and the build disagree about this corpus, and not through any of the
/// transforms.
#[test]
fn test_the_comparison_detects_a_configuration_that_does_differ() {
    let meta = support::stdlib_metadata();
    let corpus = analysable_corpus(&meta);
    // `for_lsp` differs from the default in more than one way; what matters is
    // that at least one sample's *analysis* differs under it, proving the
    // reduction to (code, span) pairs is not blind.
    let differs = corpus.iter().any(|(_, source, baseline)| {
        let tokens = match axle_lexer::tokenize(source) {
            Ok(t) => t,
            Err(_) => return false,
        };
        let Ok(program) = axle_parser::parse(tokens) else {
            return false;
        };
        let (_hir, errors) = analyze_recovering(&program, AnalyzeOptions::for_lsp(&meta));
        let lsp: Vec<Diagnostic> = errors
            .iter()
            .map(|e| (format!("{}", e.code), (e.span.start(), e.span.end())))
            .collect();
        &lsp != baseline
    });
    assert!(
        differs,
        "no sample's diagnostics differ under the LSP preset either, so this \
         harness has not been shown capable of reporting a difference"
    );
}
