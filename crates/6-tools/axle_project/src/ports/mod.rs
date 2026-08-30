//! Ports — a named, declared, checkable backend.
//!
//! A **port** is one condition and the directories that carry it. A crate
//! declares its own in `axle.toml`:
//!
//! ```toml
//! [port.win32]
//! when = { os = "windows" }
//! dirs = ["win32"]
//!
//! [port.x11]
//! when = { os = "linux" }
//! dirs = ["x11", "posix", "alsa"]
//! ```
//!
//! Three things follow from that shape, and each is there for a reason.
//!
//! **The port is named**, so a diagnostic can say *"`platform::sys_audio`
//! is not implemented for port `x11`"* instead of pointing at a
//! directory and leaving the reader to work out what it belongs to.
//!
//! **One condition, several directories.** That is what a port actually
//! is: smalt's Linux port lives in `x11/` (window, blit), `posix/`
//! (clock) and `alsa/` (audio) — three subsystems that do not move
//! together. One entry per directory would have repeated `os = "linux"`
//! three times, which is noise and an opportunity to disagree.
//!
//! **Nothing is reserved.** A directory named `linux` in a crate with no
//! `[port]` table is an ordinary directory. That is the whole difference
//! from a compiler that knows three magic names, and it is why a program
//! *about* Linux can have a `probes/linux/` without being ambushed.
//!
//! # The invariant
//!
//! > For any target, **exactly one** port is active.
//!
//! Checked when the manifest loads, without touching the disk. Everything
//! downstream is simple because of it: there is one active port, so a
//! module resolves to its portable file or to a file in one of that
//! port's directories — never "for each port that matches, try…".
//!
//! # Where each rule lives
//!
//! | Question | Module |
//! |---|---|
//! | What does the manifest declare, and is every value real (R1)? | [`table`] |
//! | Which port does this build compile, and does every promise have one (R2, R3)? | [`select`] |
//! | Which file does one module path resolve to (R4, R5, R6)? | [`resolve`] |
//! | Do the declared directories exist, and does every port implement every seam (R7, R8)? | [`audit`] |
//! | Do two ports implement one seam with the same surface (R9)? | [`surface`] |
//!
//! Entry/exit: pure over the manifest, plus the filesystem probes
//! [`audit`] needs; failures surface as [`PortError`] data, never
//! printed here.

mod audit;
pub(crate) mod resolve;
mod select;
mod surface;
mod table;
#[cfg(test)]
mod testing;

pub use audit::{SeamCoverage, SeamGap};
pub use resolve::PortResolveError;
pub use select::ActivePorts;
pub use table::{fold_features, Port, PortError, PortTable, SurfaceGap};
