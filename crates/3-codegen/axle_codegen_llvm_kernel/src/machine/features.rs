//! The CPU features LLVM knows for a target, and the verdict on a feature
//! string.
//!
//! Entry: a triple, and the value of `--target-features`. Exit: the first entry
//! of the value no backend would take, with the fault it carries, or `None`
//! when every entry names a feature of the target.
//!
//! LLVM answers an unknown feature with a warning on stderr and builds the
//! machine without it, so a misspelling costs the instructions the user asked
//! for and nothing says so in the build's own output. The names are read from
//! the backend of the triple through `feature_shim.cpp` rather than held here:
//! a feature the LLVM at hand gains is accepted with no table to update, and a
//! name it does not define cannot sit in one.

use axle_common::edit_distance;
use axle_common::target::{FeatureEntry, FeatureEntryFault};

use super::target::{
    build_machine, Machine, OptLevel, TargetMachineError, DEFAULT_RELOC, NO_FEATURES, UNNAMED_CPU,
};

/// The most features offered as "did you mean": enough to show a family
/// (`avx512f`, `avx512bw`, …) without printing the table.
const MAX_SUGGESTIONS: usize = 6;

/// One feature of a target, with LLVM's description of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feature {
    /// The name as it follows the sign: `avx512f`.
    pub name: String,
    /// LLVM's one-line description.
    pub description: String,
}

/// Why an entry of a feature string is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeatureFault {
    /// The whole value is empty or blank.
    Empty,
    /// An entry with no name: a comma with nothing beside it, or a bare sign.
    NoName,
    /// An entry with whitespace before or after it, which LLVM does not trim.
    Padded,
    /// A feature of the target with no `+` or `-` before it.
    MissingSign,
    /// The target has no feature of that name. `candidates` are the ones it
    /// most likely meant, without their sign.
    Unknown {
        /// Features whose name starts with the entry, or the nearest spelling.
        candidates: Vec<String>,
    },
}

/// The entry a feature string is refused for, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureRefusal {
    /// The entry as written.
    pub entry: String,
    /// The fault it carries.
    pub fault: FeatureFault,
}

/// The features of one target.
#[derive(Debug, Clone)]
pub struct Features {
    known: Vec<Feature>,
}

impl Features {
    /// The features the backend of `triple` defines, by name.
    ///
    /// # Errors
    /// The refusals of [`build_machine`]: a triple that resolves to no target,
    /// or a target no machine can be created for.
    pub fn of(triple: &str) -> Result<Self, TargetMachineError> {
        let machine = build_machine(
            triple,
            UNNAMED_CPU,
            NO_FEATURES,
            OptLevel::None,
            DEFAULT_RELOC,
        )?;
        let mut known = native::features_of(&machine);
        known.sort_by(|a, b| a.name.cmp(&b.name));
        known.dedup_by(|a, b| a.name == b.name);
        Ok(Self { known })
    }

    /// Every feature, by name.
    #[must_use]
    pub fn all(&self) -> &[Feature] {
        &self.known
    }

    /// The first entry of `list` the target cannot take.
    #[must_use]
    pub fn refusal_of(&self, list: &str) -> Option<FeatureRefusal> {
        if list.trim().is_empty() {
            return Some(FeatureRefusal {
                entry: list.to_string(),
                fault: FeatureFault::Empty,
            });
        }

        list.split(',').find_map(|entry| {
            let fault = self.fault_of(entry)?;
            Some(FeatureRefusal {
                entry: entry.to_string(),
                fault,
            })
        })
    }

    /// The fault of one entry, by the grammar `axle_common::target` holds: the
    /// shape of an entry is settled there, whether its name is a feature of
    /// this target is settled here.
    fn fault_of(&self, entry: &str) -> Option<FeatureFault> {
        match FeatureEntry::parse(entry) {
            Ok(parsed) => self.unknown_name(parsed.name),
            Err(FeatureEntryFault::NoName) => Some(FeatureFault::NoName),
            Err(FeatureEntryFault::Padded) => Some(FeatureFault::Padded),
            Err(FeatureEntryFault::Unsigned) => match self.defines(entry) {
                true => Some(FeatureFault::MissingSign),
                false => self.unknown_name(entry),
            },
        }
    }

    fn unknown_name(&self, name: &str) -> Option<FeatureFault> {
        match self.defines(name) {
            true => None,
            false => Some(FeatureFault::Unknown {
                candidates: self.candidates_for(&name.to_ascii_lowercase()),
            }),
        }
    }

    fn defines(&self, name: &str) -> bool {
        self.known.iter().any(|feature| feature.name == name)
    }

    /// The features an unknown `name` most likely meant: every one it is the
    /// start of (`avx512` for `avx512f`, `avx512bw`, …), else the nearest
    /// spelling.
    fn candidates_for(&self, name: &str) -> Vec<String> {
        let family: Vec<String> = self
            .known
            .iter()
            .filter(|feature| feature.name.starts_with(name))
            .take(MAX_SUGGESTIONS)
            .map(|feature| feature.name.clone())
            .collect();
        if !family.is_empty() {
            return family;
        }

        let names = self.known.iter().map(|feature| feature.name.as_str());
        match edit_distance::closest(name, names) {
            Some(nearest) => vec![nearest.to_string()],
            None => Vec::new(),
        }
    }
}

/// The C surface of `feature_shim.cpp`.
///
/// `deny(unsafe_code)` is lifted for this module alone, and only for what
/// reaches that shim: the backend's feature table has no C API.
#[allow(unsafe_code)]
mod native {
    use std::ffi::{c_char, c_void, CStr};

    use super::{Feature, Machine};

    unsafe extern "C" {
        /// Hand every feature of the machine's backend to `sink`.
        fn axle_machine_features(
            machine: *mut c_void,
            sink: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char),
            context: *mut c_void,
        );
    }

    /// Append one feature to the `Vec<Feature>` behind `context`.
    ///
    /// # Safety
    /// `context` is the `Vec<Feature>` [`features_of`] passed to the shim, no
    /// other reference to it is live, and both strings are NUL-terminated and
    /// valid for the call.
    unsafe extern "C" fn collect(
        context: *mut c_void,
        name: *const c_char,
        description: *const c_char,
    ) {
        // SAFETY: the shim calls back with the context it was given, which is
        // an exclusive `Vec<Feature>`, and with NUL-terminated strings it owns
        // for the length of this call.
        let (features, name, description) = unsafe {
            (
                &mut *context.cast::<Vec<Feature>>(),
                CStr::from_ptr(name),
                CStr::from_ptr(description),
            )
        };
        features.push(Feature {
            name: name.to_string_lossy().into_owned(),
            description: description.to_string_lossy().into_owned(),
        });
    }

    /// Every feature the backend of `machine` defines, in its table's order.
    pub(super) fn features_of(machine: &Machine) -> Vec<Feature> {
        let mut features: Vec<Feature> = Vec::new();
        let target_machine: *mut c_void = machine.llvm().as_mut_ptr().cast();
        // SAFETY: `target_machine` is the live machine `machine` owns for the
        // whole call, and `features` outlives the call and is reached only
        // through `collect`, which the shim runs on this thread.
        unsafe {
            axle_machine_features(
                target_machine,
                collect,
                std::ptr::from_mut(&mut features).cast::<c_void>(),
            );
        }
        features
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A triple the tests read the features of: the build machine's own
    /// architecture, so the backend is always the one linked in.
    const X86: &str = "x86_64-unknown-linux-gnu";
    const AARCH64: &str = "aarch64-unknown-linux-gnu";

    fn x86() -> Features {
        Features::of(X86).expect("the x86-64 backend is linked")
    }

    fn entry_fault(features: &Features, list: &str) -> Option<FeatureFault> {
        features.refusal_of(list).map(|refusal| refusal.fault)
    }

    #[test]
    fn test_features_of_x86_define_the_avx_families() {
        let features = x86();
        for name in ["avx2", "avx512f", "avx512bw", "fma", "sse4.2", "popcnt"] {
            assert!(features.defines(name), "{name}");
        }
    }

    #[test]
    fn test_features_of_a_target_describe_each_feature() {
        let features = x86();
        assert!(features
            .all()
            .iter()
            .all(|feature| !feature.description.is_empty()));
    }

    #[test]
    fn test_features_of_aarch64_are_not_those_of_x86() {
        let arm = Features::of(AARCH64).expect("the aarch64 backend is linked");
        assert!(arm.defines("neon"));
        assert!(!arm.defines("avx2"));
        assert!(!x86().defines("neon"));
    }

    #[test]
    fn test_refusal_of_a_capitalised_feature_is_refused_with_its_lowercase_spelling() {
        let refusal = x86()
            .refusal_of("+AVX2")
            .expect("LLVM ignores a name it does not spell the same");
        assert_eq!(
            refusal.fault,
            FeatureFault::Unknown {
                candidates: vec!["avx2".to_string()],
            }
        );
    }

    #[test]
    fn test_refusal_of_accepts_signed_known_features() {
        let features = x86();
        assert_eq!(features.refusal_of("+avx2"), None);
        assert_eq!(features.refusal_of("+avx2,+fma,-sse4.2"), None);
    }

    #[test]
    fn test_refusal_of_a_family_name_offers_the_family() {
        let refusal = x86().refusal_of("+avx512").expect("avx512 is a family");
        assert_eq!(refusal.entry, "+avx512");
        match refusal.fault {
            FeatureFault::Unknown { candidates } => {
                assert!(
                    candidates.contains(&"avx512f".to_string()),
                    "{candidates:?}"
                );
                assert!(candidates.len() <= MAX_SUGGESTIONS, "{candidates:?}");
            }
            other => panic!("expected an unknown feature, got {other:?}"),
        }
    }

    #[test]
    fn test_refusal_of_a_misspelling_offers_the_nearest_feature() {
        assert_eq!(
            entry_fault(&x86(), "+avx22"),
            Some(FeatureFault::Unknown {
                candidates: vec!["avx2".to_string()]
            })
        );
    }

    #[test]
    fn test_refusal_of_a_doubled_sign_is_not_a_feature() {
        for entry in ["++avx2", "+-avx2", "-+avx2"] {
            assert!(
                matches!(
                    entry_fault(&x86(), entry),
                    Some(FeatureFault::Unknown { .. })
                ),
                "{entry}"
            );
        }
    }

    #[test]
    fn test_refusal_of_an_unrelated_name_offers_nothing() {
        assert_eq!(
            entry_fault(&x86(), "+zzzzzzzz"),
            Some(FeatureFault::Unknown {
                candidates: Vec::new()
            })
        );
    }

    #[test]
    fn test_refusal_of_a_known_feature_without_a_sign_asks_for_one() {
        assert_eq!(entry_fault(&x86(), "avx2"), Some(FeatureFault::MissingSign));
    }

    #[test]
    fn test_refusal_of_names_the_entry_that_fails_not_the_whole_list() {
        let refusal = x86()
            .refusal_of("+avx2,+avx512,+fma")
            .expect("one entry fails");
        assert_eq!(refusal.entry, "+avx512");
    }

    #[test]
    fn test_refusal_of_an_entry_padded_with_whitespace_is_not_an_unknown_feature() {
        let features = x86();
        for list in ["+avx2, +fma", "+avx2 ,+fma", "+avx2,\t+fma"] {
            assert_eq!(
                entry_fault(&features, list),
                Some(FeatureFault::Padded),
                "{list:?}"
            );
        }
    }

    #[test]
    fn test_refusal_of_an_unsigned_unknown_name_offers_the_nearest_feature() {
        assert_eq!(
            entry_fault(&x86(), "avx22"),
            Some(FeatureFault::Unknown {
                candidates: vec!["avx2".to_string()]
            })
        );
    }

    #[test]
    fn test_refusal_of_empty_values_and_entries() {
        let features = x86();
        assert_eq!(entry_fault(&features, ""), Some(FeatureFault::Empty));
        assert_eq!(entry_fault(&features, "  "), Some(FeatureFault::Empty));
        assert_eq!(
            entry_fault(&features, "+avx2,,+fma"),
            Some(FeatureFault::NoName)
        );
        assert_eq!(entry_fault(&features, "+avx2,"), Some(FeatureFault::NoName));
        assert_eq!(entry_fault(&features, "+"), Some(FeatureFault::NoName));
    }

    #[test]
    fn test_refusal_of_a_feature_of_another_architecture() {
        let refusal = Features::of(AARCH64)
            .expect("the aarch64 backend is linked")
            .refusal_of("+avx2");
        assert!(matches!(
            refusal,
            Some(FeatureRefusal {
                fault: FeatureFault::Unknown { .. },
                ..
            })
        ));
    }
}
