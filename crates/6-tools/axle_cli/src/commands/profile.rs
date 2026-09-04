//! `axle profile` — build a program, run it, and say where its time went.
//!
//! Entry: a [`ProfileRequest`] from the dispatch. Exit: a report on stdout and,
//! when a sampler ran, a flamegraph beside it.
//!
//! # What this command promises
//!
//! **It always returns.** A program with a main loop is ended by the deadline
//! or by Ctrl-C, and either way the report is written for what was measured.
//! Profiling a game by playing it for twenty seconds and pressing Ctrl-C is
//! the normal way to use this, not a failure of it.
//!
//! **It always reports something.** The two samplers each need a permission
//! the machine may withhold — `perf_event_paranoid` on Linux, an elevated ETW
//! session on Windows. When one is refused the run still happens and still
//! reports wall clock, CPU split and peak resident set, with one line saying
//! what to do about the missing half.

use colored::*;
use std::path::{Path, PathBuf};

/// Everything the dispatch resolved for one profiling run.
///
/// A struct rather than eight positional arguments: half of them are numbers,
/// and `(frequency, timeout, top)` is three `u*` in a row that nothing would
/// report the swapping of (CONV-014).
pub(crate) struct ProfileRequest {
    pub input: PathBuf,
    pub opt_level: u8,
    pub frequency: u32,
    pub output: Option<PathBuf>,
    pub timeout: u64,
    pub top: usize,
    pub features: Vec<String>,
    pub args: Vec<String>,
}

pub(crate) fn profile_command(req: ProfileRequest) -> Result<(), String> {
    if !req.input.exists() {
        return Err(format!("input not found: {}", req.input.display()));
    }
    let axle_bin = std::env::current_exe()
        .map_err(|e| format!("cannot resolve current axle binary: {}", e))?;
    let svg_path = req
        .output
        .clone()
        .unwrap_or_else(|| default_svg(&req.input));

    println!(
        "{}",
        format!(
            "Profiling {} (-O{}, {} Hz, {} s cap)",
            describe(&req.input),
            req.opt_level,
            req.frequency,
            req.timeout
        )
        .cyan()
    );
    if !req.features.is_empty() {
        // Named rather than silently dropped: a profile of a build with the
        // wrong features on is a profile of a different program.
        println!("  features: {}", req.features.join(", "));
    }
    println!(
        "  {}",
        "press Ctrl-C to stop early and keep the samples".dimmed()
    );

    let spec = axle_bench::ProfileSpec {
        input: req.input.as_path(),
        axle_bin: axle_bin.as_path(),
        opt_level: req.opt_level,
        frequency: req.frequency,
        output_svg: svg_path.as_path(),
        timeout: std::time::Duration::from_secs(req.timeout),
        program_args: &req.args,
        top: req.top,
    };
    let report = axle_bench::profile_program(spec).map_err(|e| format!("{}", e))?;
    print_report(&report);
    Ok(())
}

/// The input as a line of the report names it.
///
/// `readable` folds `.` away to the empty string, which is right for a path
/// inside a message and wrong as the whole subject of one — the opening line
/// read `Profiling  (-O1, …)`. A directory falls back to its own name, which
/// is what the user calls the project.
fn describe(input: &Path) -> String {
    let readable = axle_cli::project::readable(input);
    if !readable.is_empty() {
        return readable;
    }
    project_name(input).unwrap_or_else(|| ".".to_string())
}

/// What to call the project rooted at `dir`.
///
/// The manifest's `[package] name` first, and the directory's own name only
/// when there is no manifest to ask. They usually agree; when they do not, the
/// package name is the one the author chose and the one `axle build` already
/// names the artefact after — a report that called it something else would be
/// naming a third thing.
fn project_name(dir: &Path) -> Option<String> {
    if let Ok(manifest) = axle_project::Manifest::load(dir) {
        return Some(manifest.package.name);
    }
    dir.canonicalize()
        .ok()?
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
}

/// Where the SVG goes when the user named nothing.
///
/// The input's file stem for a file, and the directory's own name for a
/// project — `voxel.svg` rather than `..svg`, which is what a stem gives for
/// `.`.
fn default_svg(input: &Path) -> PathBuf {
    let name = if input.is_dir() {
        project_name(input)
    } else {
        input.file_stem().map(|s| s.to_string_lossy().into_owned())
    };
    PathBuf::from(format!("{}.svg", name.unwrap_or_else(|| "profile".into())))
}

/// Column the hot list's numbers end at, shared by its header and its rows so
/// the two cannot drift apart.
const SAMPLE_COL: usize = 12;

fn print_report(report: &axle_bench::ProfileReport) {
    println!();
    println!("{}", "  run".bold());
    println!("    {:<14}{}", "ended", ended_text(report));
    println!("    {:<14}{}", "wall", fmt_ms(Some(report.elapsed_ms)));
    println!(
        "    {:<14}{}  user  {}  system",
        "cpu",
        fmt_ms(report.user_ms),
        fmt_ms(report.system_ms)
    );
    println!("    {:<14}{}", "peak rss", fmt_kb(report.max_rss_kb));

    match &report.sampler {
        axle_bench::Sampler::Unavailable(why) => {
            println!();
            println!("  {} {}", "no samples:".yellow().bold(), why);
        }
        axle_bench::Sampler::Used(_) if report.hot.is_empty() => {
            println!();
            println!(
                "  {} the run was too short to sample — raise --timeout, or give the \
                 program work to do",
                "no samples:".yellow().bold()
            );
        }
        axle_bench::Sampler::Used(backend) => {
            println!();
            println!(
                "{}",
                format!(
                    "  hot functions ({} samples, {})",
                    report.samples_collected, backend
                )
                .bold()
            );
            println!(
                "    {:>SAMPLE_COL$} {:>7}  {}",
                "samples".dimmed(),
                "self".dimmed(),
                "function".dimmed()
            );
            for f in &report.hot {
                println!(
                    "    {:>SAMPLE_COL$} {:>6.1}%  {}",
                    f.self_samples,
                    f.percent,
                    pretty_symbol(&f.name)
                );
            }
            if let Some(svg) = &report.svg_path {
                println!();
                println!("{}", format!("  ✓ flamegraph → {}", svg).green());
            }
            if report.hot.iter().any(|f| f.name == "main") {
                // Said rather than left for the reader to wonder about: at
                // -O2 and above most of a program's functions have been
                // folded into their callers, and the samples that landed in
                // them are attributed to whatever survived.
                println!(
                    "    {}",
                    "note: at -O2 and above, inlined functions are attributed to their \
                     caller — profile at -O1 to see the call structure"
                        .dimmed()
                );
            }
        }
    }
    println!();
}

fn ended_text(report: &axle_bench::ProfileReport) -> String {
    match report.ended {
        axle_bench::Ended::Exited => match report.exit_code {
            Some(0) | None => "the program exited".to_string(),
            Some(code) => format!("the program exited with code {code}"),
        },
        axle_bench::Ended::TimedOut => "stopped at the --timeout cap".to_string(),
        axle_bench::Ended::Interrupted => "stopped by Ctrl-C".to_string(),
    }
}

/// A duration, in the unit a reader can hold: seconds past a second,
/// milliseconds below it.
fn fmt_ms(ms: Option<f64>) -> String {
    match ms {
        None => "—".to_string(),
        Some(ms) if ms >= 1000.0 => format!("{:.2} s", ms / 1000.0),
        Some(ms) => format!("{:.0} ms", ms),
    }
}

/// A size, in the unit a reader can hold.
fn fmt_kb(kb: Option<u64>) -> String {
    match kb {
        None => "—".to_string(),
        Some(kb) if kb >= 1024 * 1024 => format!("{:.2} GiB", kb as f64 / (1024.0 * 1024.0)),
        Some(kb) if kb >= 1024 => format!("{:.1} MiB", kb as f64 / 1024.0),
        Some(kb) => format!("{kb} KiB"),
    }
}

/// A symbol as a reader wants it: the compiler's own prefixes dropped.
///
/// Done here and not in `axle_bench`, which carries no Axle dependency by
/// design — the prefixes are `axle_common::abi`'s, and this is the side that
/// already knows them.
fn pretty_symbol(sym: &str) -> String {
    for prefix in [
        axle_common::abi::stdlib_symbol::PREFIX,
        axle_common::abi::crate_symbol::PREFIX,
        axle_common::abi::runtime_symbol::PREFIX,
    ] {
        if let Some(rest) = sym.strip_prefix(prefix) {
            return rest.to_string();
        }
    }
    sym.to_string()
}

#[cfg(test)]
mod tests {
    use super::{fmt_kb, fmt_ms, pretty_symbol};

    #[test]
    fn test_fmt_ms_changes_unit_at_a_second() {
        assert_eq!(fmt_ms(Some(940.0)), "940 ms");
        assert_eq!(fmt_ms(Some(1500.0)), "1.50 s");
        assert_eq!(fmt_ms(None), "—");
    }

    #[test]
    fn test_fmt_kb_changes_unit_at_each_step() {
        assert_eq!(fmt_kb(Some(512)), "512 KiB");
        assert_eq!(fmt_kb(Some(2048)), "2.0 MiB");
        assert_eq!(fmt_kb(Some(3 * 1024 * 1024)), "3.00 GiB");
        assert_eq!(fmt_kb(None), "—");
    }

    #[test]
    fn test_pretty_symbol_drops_a_compiler_prefix_and_nothing_else() {
        assert_eq!(
            pretty_symbol("__axle_stdlib_text___txtFormatDecimal"),
            "text___txtFormatDecimal"
        );
        assert_eq!(pretty_symbol("main"), "main");
        assert_eq!(pretty_symbol("Grid.churn"), "Grid.churn");
    }
}
