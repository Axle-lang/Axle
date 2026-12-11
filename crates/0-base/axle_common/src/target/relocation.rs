//! The relocation model of a build: the one fact code generation and the link
//! must hold in the same value.
//!
//! It lives below both because neither may read the other: a back end states
//! the model when it builds its machine, the link reads it to choose between a
//! position-independent and a static link line, and a disagreement produces an
//! image that links and does not run.

/// The relocation models a build may ask for.
///
/// A back end may know more; this names the two that have a linker half. The pair
/// left out, `Default` and `DynamicNoPic`, is the reason the type exists: a
/// link line asks only *is this static* and treats every other answer as
/// position-independent, so either would put PIC flags on a link over code that is not, and
/// nothing between the back end and the linker would report it. Two variants make that
/// unwritable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reloc {
    /// Position-independent code — required by a PIE executable and a shared
    /// object, and the portable answer on every platform the back end targets.
    Pic,
    /// Position-dependent, for a fully static build.
    Static,
}
