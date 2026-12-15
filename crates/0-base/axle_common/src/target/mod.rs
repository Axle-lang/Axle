//! What a compilation target is, which of its facts a build may ask for, and
//! the relocation model code generation and the link must agree on.
//!
//! | File | Holds |
//! |---|---|
//! | `identity.rs` | [`Target`], [`Platform`], [`Arch`], the triple table, [`TargetFacts`] |
//! | `axis.rs` | the names of the axes a target is selected on |
//! | `predicate.rs` | [`TargetPredicate`], a `@target(…)` condition tested against [`TargetFacts`] |
//! | `feature_entry.rs` | [`FeatureEntry`], the grammar of one `+name` / `-name` entry |
//! | `features.rs` | [`SimdCapabilities`], the lane-width caps a CPU advertises |
//! | `relocation.rs` | [`Reloc`], the relocation model |
//!
//! Every public item of `identity.rs` is re-exported here, so a consumer
//! names `axle_common::target::Target` whichever file holds it.

pub mod axis;
pub mod feature_entry;
pub mod features;
mod identity;
pub mod predicate;
pub mod relocation;

pub use feature_entry::{FeatureEntry, FeatureEntryFault, FeatureSwitch};
pub use features::{RuntimeUpgrade, SimdCapabilities};
pub use identity::{
    all_triples, axes_of_triple, triple_for, Arch, CargoTargetError, Platform, Target, TargetFacts,
    CARGO_TARGET_ARCH_VAR, CARGO_TARGET_OS_VAR, TARGET_TRIPLE_LINUX_AARCH64,
    TARGET_TRIPLE_LINUX_X86_64, TARGET_TRIPLE_MACOS_AARCH64, TARGET_TRIPLE_MACOS_X86_64,
    TARGET_TRIPLE_WINDOWS_AARCH64, TARGET_TRIPLE_WINDOWS_X86_64,
};
pub use predicate::TargetPredicate;
pub use relocation::Reloc;

/// The value that makes `--target`, `--target-cpu` and `--target-features` list
/// what they take instead of building: the spelling `llc -mcpu=help` made the
/// one a compiler user already tries.
pub const OPTION_HELP_VALUE: &str = "help";

/// The CPU name that asks for the machine doing the compiling. Only the
/// host's own architecture can honour it, so a cross target never offers it.
pub const NATIVE_CPU: &str = "native";
