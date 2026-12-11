//! Whether a scalar integer operation reads its operands as signed.

/// Signedness of a scalar integer operation — the scalar counterpart of
/// the vector path's `HirType::Vec { signed }`. Stamped by sema's
/// `hir_analyses::scalar_signedness` from the operand type and read by
/// codegen (`ops::arith` / `ops::cmp` / `expr::casts`) to pick the
/// instruction where the signed and unsigned forms differ: `sdiv`/`udiv`,
/// `srem`/`urem`, the `SLT`/`SLE`/`SGT`/`SGE` vs `ULT`/`ULE`/`UGT`/`UGE`
/// order predicates, `sext`/`zext` widening, and `sitofp`/`uitofp`.
///
/// `u8`…`u64` are ordinary scalar types, so the stamp decides a real
/// instruction at every integer node rather than resolving one way: a node
/// the stamping pass does not reach keeps the [`ScalarSignedness::Signed`]
/// default, and codegen sign-extends an unsigned value. Which is why the
/// pass is mandatory and not an optimisation — an un-stamped node yields
/// well-formed IR that computes something else. The fact is decided once,
/// in sema, and only read here (CONV-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ScalarSignedness {
    /// Signed integer op — `sdiv`/`srem`, the `S*` order predicates,
    /// `sext` widening, `sitofp`. The witness `i8`…`i64`, a signed `enum`
    /// backing, `Bool` and `Char` carry. It is the default because it is
    /// the answer for the operand shapes that carry no stamp at all, not
    /// because it is the answer for every operand.
    #[default]
    Signed,
    /// Unsigned integer op — `udiv`/`urem`, the `U*` order predicates,
    /// `zext` widening, `uitofp`. The witness `u8`…`u64` and an unsigned
    /// `enum` backing (`enum E as u8`) carry.
    Unsigned,
}

impl ScalarSignedness {
    /// `true` for the signed witness — the boundary where codegen turns
    /// the stamp into the `signed` flag its `build_int_op` opcode table
    /// already consumes for the vector path.
    pub fn is_signed(self) -> bool {
        matches!(self, ScalarSignedness::Signed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The scalar-signedness stamp defaults to `Signed`: an unstamped op
    // node must fall to the conservative, currently-universal witness so
    // codegen keeps emitting `sdiv` / `S*` / `sext` / `sitofp`. A flipped
    // default would silently emit unsigned instructions for every scalar.
    #[test]
    fn test_scalar_signedness_defaults_to_signed() {
        assert_eq!(ScalarSignedness::default(), ScalarSignedness::Signed);
        assert!(ScalarSignedness::default().is_signed());
    }

    #[test]
    fn test_scalar_signedness_unsigned_is_not_signed() {
        assert!(!ScalarSignedness::Unsigned.is_signed());
        assert_ne!(ScalarSignedness::Signed, ScalarSignedness::Unsigned);
    }
}
