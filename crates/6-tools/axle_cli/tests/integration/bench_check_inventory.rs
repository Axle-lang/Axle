//! The bounds checks every shipped benchmark keeps, held site by site.
//!
//! [`super::bench_ir_floor`] counts the traps left in the optimised module; this
//! net names them. Each benchmark carries, beside its source, the inventory
//! `--emit=checks` writes at O1 (`<stem>.checks`): under `## kept`, one entry
//! line per guarded access with what is known about it indented underneath,
//! and under `## proven`, the accesses whose guard a pass dropped and the rule
//! it dropped it under. The kept entry lines are the contract — an access that
//! gains a guard is a regression, one that loses it is a proof the file must
//! record — and everything else is the log the next attempt at a proof starts
//! from.
//!
//! `AXLE_BLESS=1` rewrites the files from the current compiler.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use axle_codegen::OptLevel;

use super::bench_ir_floor::bench_path;
use super::ir_floor_table::BUDGETS;
use super::support::emit_checks;

/// The variable that turns a comparison into a rewrite of the inventories.
const BLESS_ENV: &str = "AXLE_BLESS";

/// The extension of an inventory file, beside the benchmark's `.axle`.
const INVENTORY_EXTENSION: &str = "checks";

/// The level the inventories are taken at — the first one the elisions run at.
const INVENTORY_LEVEL: OptLevel = OptLevel::O1;

/// The heading the guarded accesses are listed under.
const KEPT_HEADING: &str = "## kept";

/// The heading that closes the kept section.
const PROVEN_HEADING: &str = "## proven";

/// The kept entry lines of an inventory: the guarded accesses, without the
/// header, the lines indented under them, or the proven section.
fn sites(inventory: &str) -> BTreeSet<&str> {
    inventory
        .lines()
        .skip_while(|line| *line != KEPT_HEADING)
        .skip(1)
        .take_while(|line| *line != PROVEN_HEADING)
        .filter(|line| !line.starts_with(' ') && !line.is_empty())
        .collect()
}

/// What moved between the recorded inventory and the current one, as report
/// lines; empty when the sites agree.
fn moved(bench: &str, recorded: &str, current: &str) -> Vec<String> {
    let before = sites(recorded);
    let after = sites(current);
    let gained = after
        .difference(&before)
        .map(|site| format!("{bench}: guard appeared: {site}"));
    let lost = before
        .difference(&after)
        .map(|site| format!("{bench}: guard proven away (record it): {site}"));
    gained.chain(lost).collect()
}

fn inventory_path(source: &Path) -> PathBuf {
    source.with_extension(INVENTORY_EXTENSION)
}

/// Compare one benchmark, or rewrite its inventory when blessing.
fn check(bench: &str, bless: bool) -> Vec<String> {
    let source = match bench_path(bench) {
        Ok(path) => path,
        Err(e) => return vec![e],
    };
    let current = match emit_checks(source, INVENTORY_LEVEL) {
        Ok(text) => text,
        Err(e) => return vec![format!("{bench}: emit failed: {e}")],
    };
    let path = inventory_path(source);
    if bless {
        return match fs::write(&path, &current) {
            Ok(()) => Vec::new(),
            Err(e) => vec![format!("{bench}: cannot write {}: {e}", path.display())],
        };
    }
    match fs::read_to_string(&path) {
        Ok(recorded) => moved(bench, &recorded, &current),
        Err(_) => vec![format!(
            "{bench}: no inventory at {}; run with {BLESS_ENV}=1",
            path.display()
        )],
    }
}

#[test]
fn test_bench_check_inventory_matches_the_recorded_sites() {
    let bless = env::var_os(BLESS_ENV).is_some();
    let problems: Vec<String> = BUDGETS
        .iter()
        .flat_map(|budget| check(budget.bench, bless))
        .collect();
    assert!(
        problems.is_empty(),
        "bounds-check inventory moved ({BLESS_ENV}=1 rewrites it):\n{}",
        problems.join("\n")
    );
}

#[test]
fn test_bench_check_inventory_reports_a_guard_that_appears_and_one_that_goes() {
    let recorded = "# header\n## kept\n[loop 1] f a.axle:3 read xs[i]\n    length unknown\n\
                    ## proven\n[loop 0] f a.axle:9 read zs[0]\n";
    let current = "# header\n## kept\n[loop 1] f a.axle:5 read ys[j]\n    refused: x\n\
                   ## proven\n[loop 0] f a.axle:3 read xs[i]\n";
    assert_eq!(
        moved("b", recorded, current),
        vec![
            "b: guard appeared: [loop 1] f a.axle:5 read ys[j]".to_string(),
            "b: guard proven away (record it): [loop 1] f a.axle:3 read xs[i]".to_string(),
        ],
        "a proven entry is not a guard"
    );
    assert!(
        moved("b", recorded, recorded).is_empty(),
        "a reworded refusal is not a moved site"
    );
}
