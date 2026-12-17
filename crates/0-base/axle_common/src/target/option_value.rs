//! The values a `--target*` option takes that are no name of a target, a CPU or
//! a feature: they name an answer the driver gives instead.

/// The value that makes `--target`, `--target-cpu` and `--target-features` list
/// what they take instead of building: the spelling `llc -mcpu=help` made the
/// one a compiler user already tries.
pub const OPTION_HELP_VALUE: &str = "help";

/// The CPU name that asks for the machine doing the compiling. Only the
/// host's own architecture can honour it, so a cross target never offers it.
pub const NATIVE_CPU: &str = "native";
