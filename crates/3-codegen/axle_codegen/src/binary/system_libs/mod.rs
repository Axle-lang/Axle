//! The Windows system libraries every image links, and where they come from.
//!
//! A Windows image imports from the operating system and the C runtime through
//! import libraries that ship with neither Axle nor Windows: they belong to the
//! Windows SDK and the MSVC toolset. This module owns the three questions that
//! follow:
//!
//! - `required` — which libraries a link names, written down once;
//! - `sysroot` — the directory layout Axle reads them from when a machine
//!   holds them without Visual Studio;
//! - `locate` — which source serves this link: a sysroot the user named, the
//!   one Axle manages, or whatever the linker finds by itself.
//!
//! Entry: the target and the host's paths. Exit: the directories to put on the
//! link line, or a typed refusal naming what is missing and where it was
//! looked for. Nothing here reads the registry or guesses a Visual Studio
//! install: LLD already does that, and a second detection would disagree with
//! the one that decides.

mod locate;
mod required;
mod sysroot;

pub use locate::{HostPaths, SystemLibSource, SystemLibs, ENV_AXLE_SYSROOT};
pub use required::{SystemLib, WINDOWS_SYSTEM_LIBS};
pub use sysroot::Sysroot;
