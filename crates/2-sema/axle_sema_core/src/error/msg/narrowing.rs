//! Narrowing refusals — a cast or literal whose value cannot fit the type it
//! is written into, and `narrowChecked`'s misuse. Each factory states what
//! sema proved about the operand and the range the target accepts.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_hir::pretty;

use crate::error::{ErrorCode, SemanticError};

impl SemanticError {
    /// `narrowChecked` written with anything but one type argument and one value.
    pub fn checked_narrow_shape(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            "`narrowChecked` takes one target type and one value: `narrowChecked<i8>(x)`"
                .to_string(),
            span,
        )
        .with_hint(
            "The target type is what the check is against, so it is written \
             rather than inferred.",
        )
    }

    /// `narrowChecked<T>(x)` where either side is not an integer. The check is a
    /// comparison against `T`'s range, which only an integer has.
    pub fn checked_narrow_not_integer(from: &str, to: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!("`narrowChecked` converts between integers, not `{from}` to `{to}`"),
            span,
        )
        .with_hint(
            "Use `as` for a float or a pointer conversion; a checked narrowing \
             compares against the target's integer range.",
        )
    }

    /// `narrowChecked<T>(x)` where `T` holds every value of `x`'s type. The trap
    /// could not fire, so the reader's belief that one is checked is wrong.
    pub fn checked_narrow_is_lossless(from: &str, to: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!("`narrowChecked<{to}>` checks nothing here: `{to}` holds every `{from}`"),
            span,
        )
        .with_hint(
            "Drop the `narrowChecked` — the conversion is lossless — or narrow to a \
             type that cannot hold every value of the source.",
        )
    }

    /// `narrowChecked<T>(x)` whose operand sema proved is never a `T`: the trap
    /// fires on every execution, so the program cannot run.
    pub fn checked_narrow_always_traps(
        proven: &str,
        ty: &HirType,
        range: (i128, i128),
        span: Span,
    ) -> Self {
        let ty_name = pretty::pretty_type(&[], ty);
        Self::new(
            ErrorCode::E0001,
            format!(
                "`narrowChecked<{}>` always traps here: the operand is {}, and `{}` \
                 holds {}..={}",
                ty_name, proven, ty_name, range.0, range.1
            ),
            span,
        )
        .with_hint(
            "The check would fail on every execution — the belief this asserts \
             is wrong, not merely unproven.",
        )
    }

    /// A narrowing `as` whose operand sema proved no reading of the target's
    /// width can represent — the cast loses information on every execution,
    /// not merely on some.
    ///
    /// The window is the target's **width**, not its signedness: `0xFF as i8`
    /// names the byte `0xFF` and is the ordinary way to write one, so an
    /// operand that fits the width read either way is a bit pattern and is
    /// accepted. `300 as i8` is no byte at all, and is the same defect as
    /// `let y : i8 = 300`, which is rejected one line higher.
    ///
    /// Only a *provable* miss is reported. An operand whose range sema cannot
    /// bound, or one that fits on some path, truncates as `as` says it does —
    /// refusing those would reject the bounded counters and the masks that
    /// make a narrowing correct.
    pub fn narrowing_cast_out_of_range(
        proven: &str,
        ty: &HirType,
        bits: u32,
        window: (i128, i128),
        span: Span,
    ) -> Self {
        let ty_name = pretty::pretty_type(&[], ty);
        Self::new(
            ErrorCode::E0001,
            format!(
                "Cast to `{}` cannot represent the operand: it is {}, and no \
                 {}-bit value is in that range (`{}..={}`, read signed or \
                 unsigned)",
                ty_name, proven, bits, window.0, window.1
            ),
            span,
        )
        .with_hint(
            "Widen the target type, or mask the operand first (`(x & 0xff) as i8`) \
             when a truncation is what you mean.",
        )
    }

    /// Integer literal value doesn't fit the declared sized integer type
    /// (e.g. `let x : i8 = 1000;`). Sema rejects so the user sees a span'd
    /// diagnostic instead of a silent codegen-time truncation.
    pub fn int_literal_out_of_range(
        value: i128,
        ty: &HirType,
        range: (i128, i128),
        span: Span,
    ) -> Self {
        // Rendered by `pretty_type`, the one place a type is spelled for a user.
        // An enumeration here would be a second list that falls behind: this site
        // answered `<sized int>` for every type it had not been taught, naming
        // neither the type the user wrote nor why the range is what it is.
        let ty_name = pretty::pretty_type(&[], ty);
        Self::new(
            ErrorCode::E0001,
            format!(
                "Integer literal `{}` is out of range for `{}` (valid: {}..={})",
                value, ty_name, range.0, range.1
            ),
            span,
        )
        .with_hint("Use a wider integer type or pick a value within range.")
    }
}

/// How a proven operand range reads in a diagnostic: `` `7` `` for a
/// singleton, ``in `0..=9` `` for a window.
///
/// Both narrowing refusals — [`SemanticError::narrowing_cast_out_of_range`]
/// and [`SemanticError::checked_narrow_always_traps`] — say the same thing
/// about the same fact, so they say it in the same words from one place. Two
/// `format!`s of one sentence at two diagnostic sites is the duplication
/// CONV-008 names, and it drifts on the first reword.
pub fn proven_range(lo: i128, hi: i128) -> String {
    match lo == hi {
        true => format!("`{lo}`"),
        false => format!("in `{lo}..={hi}`"),
    }
}
