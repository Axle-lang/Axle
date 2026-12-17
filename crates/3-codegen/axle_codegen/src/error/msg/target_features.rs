//! Diagnostics for a `--target-features` entry the target cannot take.
//!
//! Each message names the entry, says what is wrong with it, and offers what
//! the user most likely meant, so the way out is in the message.

use axle_common::target::feature_entry::{DISABLE_SIGN, ENABLE_SIGN};
use axle_common::target::OPTION_HELP_VALUE as HELP_VALUE;

use axle_codegen_llvm_kernel::machine::{FeatureFault, FeatureRefusal};

/// `invalid --target-features …` — the entry is no feature of the target; the
/// text depends on how it fails, because the remedy differs: an unsigned name
/// needs its sign, an unknown one needs a spelling.
pub fn invalid_target_features(refusal: &FeatureRefusal) -> String {
    let entry = &refusal.entry;
    match &refusal.fault {
        FeatureFault::Empty => format!(
            "invalid --target-features: the value is empty. Name features with a sign, such \
             as `+avx2,+fma`, or leave the option out; `--target-features {HELP_VALUE}` lists \
             the features of the target"
        ),
        FeatureFault::NoName => format!(
            "invalid --target-features entry `{entry}`: it names no feature. Write each one \
             as `+name` or `-name`, separated by a single comma, as in `+avx2,+fma`"
        ),
        FeatureFault::Padded => format!(
            "invalid --target-features entry `{entry}`: it has whitespace around it, which \
             LLVM does not trim. Write the entries with no space, as in `+avx2,+fma`"
        ),
        FeatureFault::MissingSign => format!(
            "invalid --target-features entry `{entry}`: a feature is turned on with `+` and \
             off with `-`. Did you mean `{ENABLE_SIGN}{entry}`?"
        ),
        FeatureFault::Unknown { candidates } => {
            let sign = entry
                .chars()
                .next()
                .filter(|c| matches!(*c, ENABLE_SIGN | DISABLE_SIGN));
            let signed = sign.unwrap_or(ENABLE_SIGN);
            let offered: Vec<String> = candidates
                .iter()
                .map(|name| format!("`{signed}{name}`"))
                .collect();
            let hint = match offered.as_slice() {
                [] => format!("`--target-features {HELP_VALUE}` lists the features of the target"),
                [only] => {
                    format!("Did you mean {only}? `--target-features {HELP_VALUE}` lists them all")
                }
                several => format!(
                    "Did you mean one of {}? `--target-features {HELP_VALUE}` lists them all",
                    several.join(", ")
                ),
            };
            format!(
                "invalid --target-features entry `{entry}`: the target has no feature of that \
                 name. {hint}"
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(entry: &str, fault: FeatureFault) -> FeatureRefusal {
        FeatureRefusal {
            entry: entry.to_string(),
            fault,
        }
    }

    #[test]
    fn test_invalid_target_features_a_family_offers_every_member_with_the_sign_written() {
        let text = invalid_target_features(&refusal(
            "+avx512",
            FeatureFault::Unknown {
                candidates: vec!["avx512f".to_string(), "avx512bw".to_string()],
            },
        ));
        assert!(text.contains("`+avx512`"), "{text}");
        assert!(text.contains("`+avx512f`"), "{text}");
        assert!(text.contains("`+avx512bw`"), "{text}");
        assert!(text.contains("--target-features help"), "{text}");
    }

    #[test]
    fn test_invalid_target_features_a_disabled_family_keeps_the_minus() {
        let text = invalid_target_features(&refusal(
            "-avx512",
            FeatureFault::Unknown {
                candidates: vec!["avx512f".to_string()],
            },
        ));
        assert!(text.contains("`-avx512f`"), "{text}");
    }

    #[test]
    fn test_invalid_target_features_a_missing_sign_names_the_fix() {
        let text = invalid_target_features(&refusal("avx2", FeatureFault::MissingSign));
        assert!(text.contains("Did you mean `+avx2`?"), "{text}");
    }

    #[test]
    fn test_invalid_target_features_a_padded_entry_names_the_whitespace_not_a_sign() {
        let text = invalid_target_features(&refusal(" +fma", FeatureFault::Padded));
        assert!(text.contains("whitespace"), "{text}");
        assert!(!text.contains("Did you mean"), "{text}");
    }

    #[test]
    fn test_invalid_target_features_each_fault_has_its_own_message() {
        let empty = invalid_target_features(&refusal("", FeatureFault::Empty));
        let nameless = invalid_target_features(&refusal("+", FeatureFault::NoName));
        let padded = invalid_target_features(&refusal(" +fma", FeatureFault::Padded));
        let unsigned = invalid_target_features(&refusal("avx2", FeatureFault::MissingSign));
        let nothing_close = invalid_target_features(&refusal(
            "+zz",
            FeatureFault::Unknown {
                candidates: Vec::new(),
            },
        ));
        let texts = [&empty, &nameless, &padded, &unsigned, &nothing_close];
        for (index, text) in texts.iter().enumerate() {
            for other in &texts[index + 1..] {
                assert_ne!(text, other);
            }
        }
        assert!(
            nothing_close.contains("lists the features"),
            "{nothing_close}"
        );
    }
}
