//! Refusal of a `--target-cpu` name LLVM cannot build a machine for.
//!
//! Entry: the CPU string a user typed. Exit: `Ok`, or the fault that makes it
//! unusable, decided before any LLVM target machine exists.
//!
//! The check is upstream of LLVM on purpose. Given a name that is no processor,
//! LLVM warns, falls back to a 32-bit subtarget and then aborts the whole
//! process on a 64-bit request, so the refusal cannot be observed after the
//! fact. Two questions are asked in order: does the value read as one
//! processor name (not empty, not a list, not a CPU *feature* such as
//! `avx512`), then does the architecture have a processor of that name
//! ([`Processors`]).

use axle_common::target::Arch;

use super::processors::Processors;

/// Spelling families of x86 and AArch64 CPU features. A processor name never
/// starts with one of these, which is what makes the test safe without a list
/// of processors; a family matches by prefix so `avx512vl` and `sse4.2` are
/// covered together with `avx2` and `sse`.
const FEATURE_FAMILIES: &[&str] = &[
    "sse", "ssse", "avx", "fma", "bmi", "popcnt", "lzcnt", "f16c", "neon",
];

/// Characters that start a signed LLVM feature token (`+avx2`, `-sse`).
const FEATURE_SIGNS: [char; 2] = ['+', '-'];

/// Why a `--target-cpu` value cannot name a processor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuNameFault {
    /// The value is empty or blank.
    Empty,
    /// The value holds whitespace or a comma, so it is a list or a sentence and
    /// not one name.
    Malformed,
    /// The value is a CPU feature, signed (`+avx512f`) or bare (`avx512`).
    FeatureName,
    /// The architecture has no processor of that name. `closest` is the one a
    /// misspelling most likely meant.
    UnknownProcessor {
        /// A known processor within a typo of the value.
        closest: Option<&'static str>,
    },
    /// A processor LLVM knows that has no 64-bit mode.
    ThirtyTwoBitProcessor,
}

impl CpuNameFault {
    /// The fault `name` carries as a processor of `arch`: in how it is spelled
    /// first, then in whether the architecture has it.
    #[must_use]
    pub fn as_processor_of(name: &str, arch: Arch) -> Option<Self> {
        Self::in_spelling(name).or_else(|| Processors::of(arch).fault_of(name))
    }

    /// The fault in how `name` is spelled, or `None` when it reads as one
    /// processor name. All that can be asked of a triple whose processors no
    /// table holds.
    #[must_use]
    pub fn in_spelling(name: &str) -> Option<Self> {
        if name.trim().is_empty() {
            return Some(Self::Empty);
        }

        if name.chars().any(|c| c.is_whitespace() || c == ',') {
            return Some(Self::Malformed);
        }

        let lowered = name.to_ascii_lowercase();
        let signed = lowered.starts_with(FEATURE_SIGNS);
        let family = FEATURE_FAMILIES
            .iter()
            .any(|family| lowered.starts_with(*family));
        match signed || family {
            true => Some(Self::FeatureName),
            false => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A feature spelled as a processor is refused with the feature fault, in
    /// every spelling a user reaches for: bare, signed, upper case.
    #[test]
    fn test_in_spelling_refuses_a_feature_name() {
        for name in [
            "avx512", "+avx512", "avx2", "-avx2", "AVX512F", "sse4.2", "fma",
        ] {
            assert_eq!(
                CpuNameFault::in_spelling(name),
                Some(CpuNameFault::FeatureName),
                "{name}"
            );
        }
    }

    /// An empty value and a list are refused as what they are, not as features.
    #[test]
    fn test_in_spelling_refuses_empty_and_malformed_values() {
        assert_eq!(CpuNameFault::in_spelling(""), Some(CpuNameFault::Empty));
        assert_eq!(CpuNameFault::in_spelling("  "), Some(CpuNameFault::Empty));
        assert_eq!(
            CpuNameFault::in_spelling("skylake avx2"),
            Some(CpuNameFault::Malformed)
        );
        assert_eq!(
            CpuNameFault::in_spelling("haswell,znver3"),
            Some(CpuNameFault::Malformed)
        );
    }

    /// Real processor and level names pass, including the ones that merely
    /// contain a feature word (`skylake-avx512`).
    #[test]
    fn test_as_processor_of_accepts_processor_and_level_names() {
        for name in [
            "x86-64-v2",
            "x86-64-v3",
            "x86-64-v4",
            "skylake-avx512",
            "znver3",
            "generic",
        ] {
            assert_eq!(
                CpuNameFault::as_processor_of(name, Arch::X86_64),
                None,
                "{name}"
            );
        }
        assert_eq!(
            CpuNameFault::as_processor_of("apple-m1", Arch::Aarch64),
            None
        );
    }

    /// A misspelled processor reads as a name and is refused by the
    /// architecture; a feature is refused on its spelling before the table is
    /// asked.
    #[test]
    fn test_as_processor_of_asks_the_spelling_then_the_architecture() {
        assert_eq!(CpuNameFault::in_spelling("haswel"), None);
        assert_eq!(
            CpuNameFault::as_processor_of("haswel", Arch::X86_64),
            Some(CpuNameFault::UnknownProcessor {
                closest: Some("haswell")
            })
        );
        assert_eq!(
            CpuNameFault::as_processor_of("+avx512", Arch::X86_64),
            Some(CpuNameFault::FeatureName)
        );
    }
}
