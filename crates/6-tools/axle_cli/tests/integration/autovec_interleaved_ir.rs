//! IR-text guards of what the vector rewrite states about the elements it reads:
//! a record read at a stride is one wide load and a shuffle per member, and the
//! additions that form a lane index carry the overflow flags a guarded read
//! proves.
//!
//! The module read is the one Axle emits (`emit_ir_raw_for_cpu`), for the
//! baseline x86-64 CPU so the lanes sema plans are four 32-bit lanes on every
//! build machine; the optimised module would show what LLVM made of it, not
//! what the rewrite built.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw_for_cpu, workspace_root};

/// Three bytes per pixel, read as one record and split into three planes.
const INTERLEAVED: &str =
    "tests/samples/compile_pass/simd/autovec_interleaved_stride3_vs_scalar_agree.axle";

/// A guarded read at offset zero, and one at offset one over a runtime range.
const INDEX_EXACTNESS: &str = "tests/samples/compile_pass/simd/autovec_index_exactness_ir.axle";

/// The CPU whose 128-bit registers fix the lane count the guards read.
const BASELINE_CPU: &str = "x86-64";

/// Elements of one record of the sample's image.
const RECORD: u32 = 3;

/// Lanes of the baseline plan over 32-bit lanes.
const LANES: u32 = 4;

/// The interleaved chain bases of an integer reduction at the baseline: one
/// vector of lanes apart, three chains past the first.
const CHAIN_BASES: [u32; 3] = [LANES, 2 * LANES, 3 * LANES];

fn raw_ir(sample: &str) -> String {
    let path = workspace_root().join(sample);
    emit_ir_raw_for_cpu(&path, OptLevel::O1, Some(BASELINE_CPU))
        .unwrap_or_else(|e| panic!("{sample} must compile: {e:?}"))
}

/// The body of `@name` in `ir`.
fn function_body<'a>(ir: &'a str, name: &str) -> &'a str {
    let head = format!("@{name}(");
    let start = ir
        .lines()
        .position(|l| l.starts_with("define") && l.contains(&head))
        .unwrap_or_else(|| panic!("no definition of @{name} in the IR"));
    let offset: usize = ir.lines().take(start).map(|l| l.len() + 1).sum();
    let rest = &ir[offset..];
    let end = rest.find("\n}").unwrap_or(rest.len());
    &rest[..end]
}

/// The `i32` additions of `body` whose second operand is the literal `operand`,
/// but the loops' own counter updates: the step of a vector loop adds a chunk
/// width too, and no index is formed there.
fn additions_of(body: &str, operand: u32) -> Vec<&str> {
    let tail = format!(", {operand}");
    let mut in_update = false;
    let mut found = Vec::new();
    for line in body.lines() {
        // A block label starts a line and may be followed by a `; preds` note.
        let starts_block = !line.starts_with(char::is_whitespace)
            && !line.starts_with("define")
            && line.contains(':');
        if starts_block {
            in_update = line.starts_with("for.update");
            continue;
        }
        let is_sum = line.contains(" = add ") && line.contains(" i32 ");
        if !in_update && is_sum && line.trim_end().ends_with(&tail) {
            found.push(line);
        }
    }
    found
}

#[test]
fn test_interleaved_read_is_one_wide_load_and_a_shuffle_per_member() {
    let ir = raw_ir(INTERLEAVED);
    let body = function_body(&ir, "convert");
    let wide = format!("load <{} x i8>", RECORD * LANES);

    assert!(
        body.matches(&wide).count() >= RECORD as usize,
        "each member reads the records whole — `{wide}` must appear for every member:\n{body}"
    );

    for member in 0..RECORD {
        let picks: Vec<String> = (0..LANES)
            .map(|record| format!("i32 {}", record * RECORD + member))
            .collect();
        let mask = format!("<{LANES} x i32> <{}>", picks.join(", "));

        assert!(
            body.contains(&mask),
            "member {member} must be kept by `{mask}`:\n{body}"
        );
    }
}

#[test]
fn test_covered_read_forms_its_chain_indices_without_wrapping() {
    let ir = raw_ir(INDEX_EXACTNESS);
    let body = function_body(&ir, "guarded_total");

    for base in CHAIN_BASES {
        let sums = additions_of(body, base);

        assert!(
            !sums.is_empty(),
            "the chain at `counter + {base}` must be formed — the loop must be vectorised:\n{body}"
        );
        assert!(
            sums.iter().all(|l| l.contains("add nuw nsw ")),
            "`counter + {base}` indexes a covered read and must carry `nuw nsw`:\n{}",
            sums.join("\n")
        );
    }
}

/// An index one past the range's end may leave the counter's type when the end
/// is a runtime value, so its additions wrap.
#[test]
fn test_read_ahead_of_a_runtime_range_forms_its_chain_indices_wrapping() {
    let ir = raw_ir(INDEX_EXACTNESS);
    let body = function_body(&ir, "ahead_total");

    for base in CHAIN_BASES {
        let shifted = base + 1;
        let sums = additions_of(body, shifted);

        assert!(
            !sums.is_empty(),
            "the chain at `counter + {shifted}` must be formed — the loop must be vectorised:\n{body}"
        );
        assert!(
            sums.iter()
                .all(|l| !l.contains("nuw") && !l.contains("nsw")),
            "`counter + {shifted}` is not backed by a literal range and must wrap:\n{}",
            sums.join("\n")
        );
    }
}
