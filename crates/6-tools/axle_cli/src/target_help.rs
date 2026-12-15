//! `help` as the value of `--target`, `--target-cpu` or `--target-features`:
//! what the option takes, printed in place of a build.
//!
//! Entry: the triple, the CPU and the feature string the command line named.
//! Exit: the listing on stdout and the end of the process, or nothing when none
//! of the three is `help`.
//!
//! A value is otherwise learnt by getting it wrong, so the listing is asked for
//! by name. The triples and the processors are the tables the compiler checks a
//! value against, and the features are the ones the target's own backend
//! defines, so what is listed is what is accepted.

use std::process;

use colored::Colorize;

use axle_common::target::{self, Target, OPTION_HELP_VALUE};

use axle_codegen::{target_features, Processors};

/// The name that stands for the machine compiling, accepted by `--target-cpu`
/// beside the processors.
const NATIVE_CPU: &str = "native";

/// The width the feature names are padded to in the listing, so the
/// descriptions line up.
const FEATURE_NAME_COLUMN: usize = 22;

/// The triples `--target` takes, the host's marked.
pub(crate) fn triples_listing() -> String {
    let host = Target::host().triple();
    let mut listing = String::from("supported targets:\n");
    for triple in target::all_triples() {
        let mark = match triple == host {
            true => "  (the host)",
            false => "",
        };
        listing.push_str(&format!("  {triple}{mark}\n"));
    }
    listing
}

/// The processors `--target-cpu` takes on `target`.
pub(crate) fn processors_listing(target: Target) -> String {
    let mut listing = format!("processors of {}:\n", target.triple());
    for name in Processors::of(target.arch).names() {
        listing.push_str(&format!("  {name}\n"));
    }
    listing.push_str(&format!(
        "  {NATIVE_CPU}  (the machine compiling; not for a binary shipped elsewhere)\n"
    ));
    listing.push_str("\nCPU features go to `--target-features`, as in `+avx2,+fma`.\n");
    listing
}

/// The features `--target-features` takes on `target`, each with LLVM's
/// description.
pub(crate) fn features_listing(target: Target) -> Result<String, String> {
    let features = target_features(target.triple())?;
    let mut listing = format!(
        "features of {} (write `+name` to enable, `-name` to disable):\n",
        target.triple()
    );
    for feature in features.all() {
        listing.push_str(&format!(
            "  {:<FEATURE_NAME_COLUMN$} {}\n",
            feature.name, feature.description
        ));
    }
    Ok(listing)
}

/// Print the listing of each option whose value is `help` and end the process;
/// return when none is. `target` is the build's, the host's when none was named.
pub(crate) fn answer_and_exit(target: Option<Target>, cpu: Option<&str>, features: Option<&str>) {
    let target = target.unwrap_or_else(Target::host);

    if cpu == Some(OPTION_HELP_VALUE) {
        print!("{}", processors_listing(target));
        process::exit(0);
    }

    if features == Some(OPTION_HELP_VALUE) {
        match features_listing(target) {
            Ok(listing) => {
                print!("{listing}");
                process::exit(0);
            }
            Err(e) => {
                eprintln!("{}", format!("error: {e}").red());
                process::exit(1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linux_x86() -> Target {
        Target::from_triple("x86_64-unknown-linux-gnu").expect("a supported triple")
    }

    #[test]
    fn test_triples_listing_names_every_supported_triple_and_marks_the_host() {
        let listing = triples_listing();
        for triple in target::all_triples() {
            assert!(listing.contains(triple), "{triple}");
        }
        assert_eq!(listing.matches("(the host)").count(), 1, "{listing}");
    }

    #[test]
    fn test_processors_listing_offers_the_levels_the_cpu_flag_takes() {
        let listing = processors_listing(linux_x86());
        for name in ["x86-64-v3", "x86-64-v4", "skylake", "znver3", "native"] {
            assert!(listing.contains(name), "{name}\n{listing}");
        }
        assert!(listing.contains("--target-features"), "{listing}");
    }

    #[test]
    fn test_features_listing_describes_each_feature_of_the_target() {
        let listing = features_listing(linux_x86()).expect("the backend is linked");
        assert!(listing.contains("avx512f"), "{listing}");
        assert!(listing.contains("+name"), "{listing}");
        let described = listing
            .lines()
            .skip(1)
            .all(|line| line.split_whitespace().count() >= 2);
        assert!(described, "{listing}");
    }
}
