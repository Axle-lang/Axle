//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: axle_common (L1).
//!
//! The link: a set of object files and the Axle archives → an executable.
//!
//! The crate generates no code and reads no program. It is handed object
//! files by whichever back end wrote them, and names no back end in return:
//! the one linker that runs inside the compiler is lent by the caller
//! ([`CoffLinker`]).
//!
//! One concern per module:
//!
//! - `target` — the platform and architecture an image is built for.
//! - `linker` — objects → executable. `lld-link` in the compiler's process for
//!   Windows targets; lld through `cc -fuse-ld=lld` for Unix targets, with an
//!   `ld.lld` alias for distros that ship only versioned binaries.
//! - `lib_lookup` — the precompiled Axle staticlibs, found by a relocatable
//!   search over dev (`target/{profile}/`) and FHS (`<prefix>/lib/axle/`)
//!   layouts. The set is that module's `ARCHIVES` table and is not restated
//!   here: a link line carrying a subset of it compiles nothing.
//! - `system_libs` — the Windows SDK and C runtime import libraries a Windows
//!   image links, and which source serves them: a sysroot, or the linker's own
//!   search.
//! - `error` — [`LinkError`] and the wording of every failure.

mod error;
mod lib_lookup;
mod linker;
pub mod system_libs;

pub use error::LinkError;
pub use lib_lookup::{RuntimeArchives, ARCHIVE_COUNT};
pub use linker::{
    link_to_executable, CoffLinker, LinkConfig, LinkRequest, LldRefusal, ENV_AXLE_DEBUG_INFO,
};
