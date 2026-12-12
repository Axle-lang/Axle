//! An enum payload operand reaches its field at the field's width.
//!
//! A payload field is an assignment slot, and every other one materialises the
//! operand into it. This one did not: assignability accepted an `i32` into an
//! `i64` field and the operand kept its own type, so codegen stored four bytes
//! into an eight-byte slot. The value read back only because the union is
//! zeroed first and the machine is little-endian — a correctness that no rule
//! states and nothing holds.
//!
//! Written against `analyze_code` rather than a hand-built ctor: it is the real
//! front end's output that has to carry the cast, and a hand-built payload
//! would only prove the test agrees with the author's model of it.

use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::HirStmtKind;

use crate::analyze_code;

/// The payload operands of the program's single `EnumCtor`.
fn payload_of(source: &str) -> Vec<HirExpr> {
    let hir = analyze_code(source).expect("fixture must analyse");
    let mut found = None;
    for f in &hir.functions {
        for s in &f.body.stmts {
            if let HirStmtKind::VariableDecl(d) = &s.kind {
                if let Some(HirExprKind::EnumCtor { payload, .. }) =
                    d.init.as_ref().map(|v| &v.kind)
                {
                    found = Some(payload.clone());
                }
            }
        }
    }
    found.expect("the fixture declares one enum construction in a `let`")
}

#[test]
fn test_enum_payload_literal_is_born_at_the_field_width() {
    let payload = payload_of(
        "enum E { Q, K(i64) }\n\
         fn main() : i32 { var k : E = E::K(11); return 0; }",
    );
    let arg = &payload[0];
    assert_eq!(
        arg.ty,
        HirType::I64,
        "the operand must carry the field's type, not its own"
    );
    // A literal has no width of its own: the slot gives it one as it is
    // lowered, as a `let`, a store and a struct field do.
    assert!(
        matches!(arg.kind, HirExprKind::IntLiteral(_)),
        "a literal written into a payload adopts the field's width: {:?}",
        arg.kind
    );
}

#[test]
fn test_enum_payload_narrower_value_is_widened_to_the_field() {
    let payload = payload_of(
        "enum E { Q, K(i64) }\n\
         fn main() : i32 { let n : i32 = 11; var k : E = E::K(n); return 0; }",
    );
    let arg = &payload[0];
    assert_eq!(
        arg.ty,
        HirType::I64,
        "the operand must carry the field's type, not its own"
    );
    assert!(
        matches!(
            &arg.kind,
            HirExprKind::Cast(c) if c.kind == CastKind::IntWidening
        ),
        "the widening must be an explicit cast node — without it codegen has \
         nothing to emit the `sext` from, and stores the narrow value into the \
         wide slot: {:?}",
        arg.kind
    );
}

#[test]
fn test_enum_payload_matching_width_takes_no_cast() {
    let payload = payload_of(
        "enum E { Q, K(i32) }\n\
         fn main() : i32 { var k : E = E::K(11); return 0; }",
    );
    // The wrap is a materialisation, not a blanket rewrite: an operand already
    // at the field's type is left exactly as it was, so the HIR every later
    // pass was built against does not gain a node per payload argument.
    assert_eq!(payload[0].ty, HirType::I32);
    assert!(
        !matches!(payload[0].kind, HirExprKind::Cast(_)),
        "an operand already at the field's width must not be wrapped"
    );
}
