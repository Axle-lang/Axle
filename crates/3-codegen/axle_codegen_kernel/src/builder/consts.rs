//! The **value** door for an integer constant: a number, checked against the
//! type that will hold it.
//!
//! Entry: an LLVM integer type and a value. Exit: a constant of that type, or
//! a refusal naming the value and the window.
//!
//! # Two questions, and only one of them was answered
//!
//! A constant reaching LLVM is one of two things, and they want opposite
//! treatment:
//!
//! | | what it is | what a width that cannot hold it means |
//! |---|---|---|
//! | **a pattern** | bits chosen for their positions — `1 << sign_pos`, an `int_min` mask, a tag | truncation is the intent; the pattern was written *for* that width |
//! | **a value** | a number the program means — a length, an offset, a limit, a discriminant | the number is not the one that will be emitted, and nothing says so |
//!
//! [`super::FnBuilder::const_int_of`] and
//! [`super::FnBuilder::const_of_kind`] answer the first, deliberately:
//! `const_of_kind`'s doc states that two's-complement reduction is what the
//! hardware does and that sema range-checks a source literal upstream. That
//! reasoning holds, and nothing here changes it.
//!
//! The second had no door, so it went through inkwell's:
//! `IntType::const_int(value: u64, sign_extend: bool)`, which takes a `u64`
//! and a flag and checks neither against the type.
//! `i8_type().const_int(300, false)` is `44`, silently — the same loss the
//! front end refuses at a narrowing `as`, arriving instead at the site that
//! mints the constant, where no analysis is left to catch it.
//!
//! [`super::FnBuilder::const_exact`] is that door. Choosing between the two is
//! the one judgement a call site keeps, and it is the judgement it should
//! keep: only the site knows whether it wrote a number or a bit pattern.
//!
//! # Which reading the window takes
//!
//! [`IntWindow::either_reading`] — `[-128, 255]` at eight bits. An LLVM
//! integer type carries a width and no signedness, so this is the only window
//! that answers "can this type hold this value" without the caller first
//! stating a reading it may not have. `0xFF` and `-1` are both eight-bit
//! values, and a rule admitting one and refusing the other would reject
//! writing a byte pattern. It is the same union the front end's
//! provable-truncation refusal takes, so a constant the back end mints and a
//! cast the front end refuses answer to one definition of "fits".
//!
//! # About the extension flag
//!
//! It decides nothing at this call shape, and that is worth stating because a
//! parameter that does nothing everywhere is one a reader eventually believes
//! in. `value as u64` is the full two's-complement pattern, already as wide as
//! the door accepts, so LLVM truncates to the type and the flag has no bit
//! left to choose for any width up to 64.
//! `test_int_ignores_the_extension_flag_at_this_call_shape` holds that rather
//! than assuming it.
//!
//! # Which way conservative runs
//!
//! Towards **refusing**. A rejected constant is a typed error at the site that
//! asked for it, naming the value and the window; an accepted wrong one is a
//! literal in the emitted program that no later pass has any reason to
//! question. There is no third outcome to trade against.

use inkwell::types::IntType;
use inkwell::values::IntValue;

use super::{FnBuilder, IntWindow, IrError, IrResult};

/// The value is not one the type's width holds under either reading.
const VALUE_OUTSIDE_WIDTH: &str = "const_exact: the type's width holds no such value";

/// The width has no representable window — over 64 bits, which LLVM's
/// `u64`-taking constant door could not carry regardless.
const WIDTH_HAS_NO_WINDOW: &str = "const_exact: no window for a width past 64 bits";

impl<'ctx> FnBuilder<'ctx, '_> {
    /// `value` as a constant of `ty`, refused when the width does not hold it.
    ///
    /// The **value** door — see the module doc for the pattern one, and for
    /// why the choice between them belongs to the call site.
    ///
    /// # Errors
    /// [`IrError::Shape`] when `ty`'s width holds no such value under either
    /// reading, or when that width is past 64 bits. The detail names the value
    /// and the window, in the order a reader needs them.
    pub fn const_exact(&self, ty: IntType<'ctx>, value: i128) -> IrResult<IntValue<'ctx>> {
        let bits = ty.get_bit_width();
        let window = IntWindow::either_reading(bits)
            .ok_or_else(|| IrError::shape_detail(WIDTH_HAS_NO_WINDOW, format!("i{bits}")))?;
        if !window.holds(value) {
            return Err(IrError::shape_detail(
                VALUE_OUTSIDE_WIDTH,
                format!(
                    "{value} is not an i{bits}: {}..={} read signed or unsigned",
                    window.min, window.max
                ),
            ));
        }
        // `value as u64` is the full two's-complement pattern, so LLVM
        // truncates it to `bits` and the extension flag has nothing left to
        // decide — see the module doc, and the test that pins it.
        Ok(ty.const_int(value as u64, value < 0))
    }
}
