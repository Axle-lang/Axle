//! Diagnostics for a `--target-cpu` value that cannot name a processor.
//!
//! Each message says what is wrong with the value, why LLVM cannot take it, and
//! the option or name that does what the user most likely meant.

use axle_codegen_llvm_kernel::machine::CpuNameFault;

/// `invalid --target-cpu …` — the value is no processor name; the text depends
/// on how it fails, because the remedy differs: an empty value needs a name, a
/// list needs `--target-features`, a feature needs the other option.
pub fn invalid_target_cpu(name: &str, fault: CpuNameFault) -> String {
    match fault {
        CpuNameFault::Empty => "invalid --target-cpu: the value is empty. Name a processor, \
             such as `x86-64-v3`, `skylake` or `native`, or leave the option out to build \
             for the portable baseline"
            .to_string(),
        CpuNameFault::Malformed => format!(
            "invalid --target-cpu `{name}`: a processor name holds no spaces and no commas. \
             Pass one processor, such as `--target-cpu x86-64-v3`; to enable several CPU \
             features use `--target-features +avx2,+fma`"
        ),
        CpuNameFault::FeatureName => format!(
            "invalid --target-cpu `{name}`: this names a CPU feature, not a processor, and \
             LLVM cannot build a machine for it. Enable a feature with `--target-features \
             +avx512f`, or name a processor or level instead, such as `--target-cpu x86-64-v4`, \
             `--target-cpu skylake-avx512` or `--target-cpu native`"
        ),
        CpuNameFault::UnknownProcessor {
            closest: Some(closest),
        } => format!(
            "invalid --target-cpu `{name}`: the target architecture has no processor of \
             that name. Did you mean `{closest}`?"
        ),
        CpuNameFault::UnknownProcessor { closest: None } => format!(
            "invalid --target-cpu `{name}`: the target architecture has no processor of \
             that name. Name a processor or level of the architecture being built for, or \
             `native` for the machine compiling"
        ),
        CpuNameFault::ThirtyTwoBitProcessor => format!(
            "invalid --target-cpu `{name}`: this processor has no 64-bit mode, and Axle \
             builds 64-bit code only. Name a 64-bit processor or level, such as \
             `--target-cpu x86-64-v2`"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A feature name is told apart from a processor and sent to the option that
    /// takes features; a message that only said "invalid" would leave the user
    /// guessing which option to move it to.
    #[test]
    fn test_invalid_target_cpu_feature_name_points_at_target_features() {
        let text = invalid_target_cpu("avx512", CpuNameFault::FeatureName);
        assert!(text.contains("`avx512`"), "{text}");
        assert!(text.contains("CPU feature"), "{text}");
        assert!(text.contains("--target-features"), "{text}");
        assert!(text.contains("x86-64-v4"), "{text}");
    }

    /// Each fault has its own remedy, so the three texts must differ.
    #[test]
    fn test_invalid_target_cpu_each_fault_has_its_own_message() {
        let empty = invalid_target_cpu("", CpuNameFault::Empty);
        let list = invalid_target_cpu("a,b", CpuNameFault::Malformed);
        let feature = invalid_target_cpu("a", CpuNameFault::FeatureName);
        assert!(empty.contains("empty"), "{empty}");
        assert!(
            list.contains("`a,b`") && list.contains("no commas"),
            "{list}"
        );
        assert_ne!(list, feature);
        assert_ne!(empty, feature);
    }

    /// A message is read by a user, so a run of spaces from a swallowed line
    /// continuation must not survive into it.
    #[test]
    fn test_invalid_target_cpu_messages_have_no_runs_of_spaces() {
        for (name, fault) in [
            ("", CpuNameFault::Empty),
            ("a,b", CpuNameFault::Malformed),
            ("avx512", CpuNameFault::FeatureName),
            (
                "haswel",
                CpuNameFault::UnknownProcessor {
                    closest: Some("haswell"),
                },
            ),
            ("nope", CpuNameFault::UnknownProcessor { closest: None }),
            ("i386", CpuNameFault::ThirtyTwoBitProcessor),
        ] {
            let text = invalid_target_cpu(name, fault);
            assert!(!text.contains("  "), "a run of spaces in: {text}");
        }
    }
}
