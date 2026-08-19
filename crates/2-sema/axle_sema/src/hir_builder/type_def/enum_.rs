//! `EnumDecl` → `HirTypeDef::Enum` lowering.
//!
//! Filename is `enum_.rs` because `enum` is a Rust keyword.
//!
//! Stamps the two facts codegen later transcribes: the **backing** integer
//! type (tag width, default `i32`) and each variant's **discriminant** (the
//! runtime tag) — explicit (`Red = 5`) or auto-incremented (`prev + 1`).

use crate::error::SemanticError;
use crate::hir_builder::ctx::{LowerCtx, MethodEntry};
use crate::hir_builder::int_eval::limits;
use crate::hir_builder::types::resolve_type;
use axle_ast::declaration::EnumDecl;
use axle_ast::expression::{BinaryOp, Expression, ExpressionKind, UnaryOp};
use axle_diagnostics::Span;
use axle_hir::{FunctionId, HirEnumVariant, HirType, HirTypeDef, MethodId, TypeId};
use std::collections::{HashMap, HashSet};

/// Backing type when no `: T` annotation is present.
const DEFAULT_BACKING: HirType = HirType::I32;

pub(in crate::hir_builder) fn enum_def(
    ctx: &mut LowerCtx,
    id: TypeId,
    decl: &EnumDecl,
    span: Span,
) -> HirTypeDef {
    let backing = resolve_backing(ctx, decl, span);

    // Diagnose duplicate variant names. Without this `scoped_path`
    // would silently bind to the first occurrence and the others
    // become unreachable.
    let mut seen_names: HashSet<&str> = HashSet::new();
    for v in &decl.variants {
        if !seen_names.insert(v.name.as_str()) {
            ctx.err(SemanticError::duplicate_enum_variant(
                &decl.name, &v.name, v.span,
            ));
        }
    }

    // Resolve each discriminant: explicit value, else `prev + 1` (0 for
    // the first). A tag must fit the backing type and be unique across the
    // enum — two variants with the same tag are indistinguishable at run
    // time, which would break `match` dispatch.
    let mut variants = Vec::with_capacity(decl.variants.len());
    let mut next: i128 = 0;
    let mut seen_disc: HashMap<i128, String> = HashMap::new();
    for v in &decl.variants {
        let fields: Vec<HirType> = v
            .fields
            .iter()
            .map(|t| resolve_type(ctx, t, v.span))
            .collect();
        // Scalar payloads (no drop glue) plus every resource-owning field a
        // tag-keyed `DropEnumPayload` releases at scope exit are lowered:
        // `string` → `axle_string_free`, an owning object `HeapOwned<User>` →
        // dtor-then-free, a `Shared<T>` → a strong `RefcountDec` (balanced by
        // the `refcount_balance` inc at the `EnumCtor`), a `Weak<T>` →
        // `axle_weak_decrement`, and a dynamic `T[]` → the per-element walk +
        // tier-correct buffer free. An unsupported shape (a static `T[N]`, a
        // tuple / vector / nested aggregate) is rejected with E0001.
        for ft in &fields {
            if !is_supported_payload(ft) {
                let pretty = ctx.pretty_type(ft);
                ctx.err(SemanticError::enum_payload_unsupported(
                    &decl.name, &v.name, &pretty, v.span,
                ));
            }
        }
        let discriminant = resolve_discriminant(ctx, decl, v, next);
        if !limits::fits(discriminant, &backing) {
            let backing_name = ctx.pretty_type(&backing);
            ctx.err(SemanticError::enum_discriminant_out_of_range(
                &decl.name,
                &v.name,
                discriminant,
                &backing_name,
                v.span,
            ));
        }
        if let Some(prev) = seen_disc.insert(discriminant, v.name.clone()) {
            ctx.err(SemanticError::duplicate_enum_discriminant(
                &decl.name,
                &v.name,
                &prev,
                discriminant,
                v.span,
            ));
        }
        // Auto-increment for the next variant. `saturating_add` instead
        // of `wrapping_add` so a variant pinned at `i64::MAX` does not wrap
        // its successor to `i64::MIN` (which `fits(i64)` would silently
        // accept). On overflow we hold at `i64::MAX`: a following auto
        // variant then collides with `i64::MAX` and is reported as a
        // duplicate discriminant rather than wrapping unnoticed.
        next = discriminant.saturating_add(1);
        variants.push(HirEnumVariant {
            name: v.name.clone(),
            fields,
            // Narrowed, not widened: the field is stamped at the backing type's
            // width, and `limits::fits` above proved the value fits a backing
            // type no wider than `i64`. A value that still does not convert has
            // already been reported, so `0` stands in for a variant the program
            // will not compile with.
            discriminant: i64::try_from(discriminant).unwrap_or(0),
            span: v.span,
        });
    }

    // Resolve each named trait to its `TypeId`. On a miss we emit the
    // diagnostic but skip the entry — no `TypeId::new(0)` sentinel leaks
    // into `implements` (CONV-025). Mirrors `struct_def`.
    let implements = decl
        .implements
        .iter()
        .filter_map(|name| match ctx.naming.ids.lookup_type(name) {
            Some(tid) => Some(tid),
            None => {
                ctx.err(SemanticError::undefined_type(name, span));
                None
            }
        })
        .collect();
    let (methods, method_table) = build_enum_method_table(ctx, id, decl);
    ctx.naming.sigs.method_tables.insert(id, method_table);
    HirTypeDef::Enum {
        name: decl.name.clone(),
        backing,
        variants,
        implements,
        methods,
        span,
    }
}

/// Pair each inherent enum method with the `FunctionId` reserved by
/// `preregister_ids::on_enum` (declaration-order-aligned in
/// `class_method_decl_fids`), producing the method-id list (`MethodId.0`
/// indexes it) and the name → `MethodEntry` overload table method
/// resolution consults. Mirrors the struct path's `build_struct_method_table`.
fn build_enum_method_table(
    ctx: &LowerCtx,
    id: TypeId,
    decl: &EnumDecl,
) -> (Vec<FunctionId>, HashMap<String, Vec<MethodEntry>>) {
    let fids: Vec<FunctionId> = ctx
        .naming
        .sigs
        .class_method_decl_fids
        .get(&id)
        .cloned()
        .unwrap_or_default();
    let mut method_ids: Vec<FunctionId> = Vec::new();
    let mut method_table: HashMap<String, Vec<MethodEntry>> = HashMap::new();
    for (pos, m) in decl.methods.iter().enumerate() {
        let Some(fid) = fids.get(pos).copied() else {
            continue;
        };
        let meth_id = MethodId::new(method_ids.len() as u32);
        method_ids.push(fid);
        method_table
            .entry(m.name.clone())
            .or_default()
            .push(MethodEntry {
                method: meth_id,
                function: fid,
            });
    }
    (method_ids, method_table)
}

/// A payload field type the enum lowering supports: scalars (no drop glue),
/// plus the resource-owning fields the tag-keyed `DropEnumPayload` can
/// release — `string`, an owning object pointer (`HeapOwned<User>`), a
/// `Shared<T>` / `Weak<T>` reference, and a dynamic `T[]` buffer — recognised
/// by the single [`HirType::enum_payload_owns_resource`] predicate the drop
/// path also keys off. A static `T[N]` and aggregate shapes (tuple / vector /
/// nested enum) are not accepted (no drop lowering emits their teardown).
fn is_supported_payload(ty: &HirType) -> bool {
    let is_scalar = matches!(
        ty,
        HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::U8
            | HirType::U16
            | HirType::U32
            | HirType::U64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
    );
    is_scalar || ty.enum_payload_owns_resource()
}

/// Resolve the backing integer type, defaulting to `i32`. A non-integer
/// annotation is a hard error (the tag must be a sized integer).
fn resolve_backing(ctx: &mut LowerCtx, decl: &EnumDecl, span: Span) -> HirType {
    let Some(ast_ty) = &decl.backing else {
        return DEFAULT_BACKING;
    };
    let ty = resolve_type(ctx, ast_ty, span);
    if limits::signed_range_of(&ty).is_some() {
        ty
    } else {
        let pretty = ctx.pretty_type(&ty);
        ctx.err(SemanticError::enum_backing_not_integer(
            &decl.name, &pretty, span,
        ));
        DEFAULT_BACKING
    }
}

/// The discriminant for one variant: the const-folded explicit initializer
/// when present (a non-const initializer is an error and falls back to the
/// auto value), else the running auto-increment counter.
fn resolve_discriminant(
    ctx: &mut LowerCtx,
    decl: &EnumDecl,
    variant: &axle_ast::declaration::EnumVariant,
    auto: i128,
) -> i128 {
    match &variant.discriminant {
        None => auto,
        Some(expr) => match eval_const_int(expr) {
            Some(value) => value,
            None => {
                ctx.err(SemanticError::enum_discriminant_not_const(
                    &decl.name,
                    &variant.name,
                    variant.span,
                ));
                auto
            }
        },
    }
}

/// Fold a discriminant initializer to a constant `i64`. Mirrors
/// `int_eval::try_eval` but operates on the **AST** (enum lowering runs in
/// the type-def phase, before expressions are lowered to HIR and with no
/// function context). Returns `None` for anything non-constant or an
/// arithmetic/shift overflow — the caller reports it.
///
/// **Width policy (deliberate):** the whole expression is evaluated in
/// `i64`, then the caller (`enum_def`) validates the *final* value against
/// the backing width via `limits::fits`. Intermediate sub-terms are **not**
/// reduced to the backing width. This differs from `int_eval`'s runtime-
/// wrap semantics but is sound here because the discriminant *is* the
/// constant baked into the tag — there is no runtime re-evaluation of the
/// expression that could diverge, so a narrow-backing enum whose sub-terms
/// overflow the backing (but whose final value fits) is accepted with its
/// i64-computed value by design.
fn eval_const_int(expr: &Expression) -> Option<i128> {
    match &expr.kind {
        ExpressionKind::IntLiteral(v) => Some(*v),
        ExpressionKind::Unary { op, operand } => {
            let v = eval_const_int(operand)?;
            match op {
                UnaryOp::Negate => v.checked_neg(),
                UnaryOp::BitNot => Some(!v),
                UnaryOp::LogicalNot => None,
            }
        }
        ExpressionKind::Binary { left, op, right } => {
            let l = eval_const_int(left)?;
            let r = eval_const_int(right)?;
            apply_bin(op, l, r)
        }
        _ => None,
    }
}

/// Constant-fold one binary op over two evaluated integers, with the same
/// checked discipline as `int_eval` (overflow / div-by-zero / out-of-range
/// shift → `None`). Non-integer ops (comparison, logical, range) → `None`.
fn apply_bin(op: &BinaryOp, l: i128, r: i128) -> Option<i128> {
    match op {
        BinaryOp::Add => l.checked_add(r),
        BinaryOp::Sub => l.checked_sub(r),
        BinaryOp::Mul => l.checked_mul(r),
        BinaryOp::Div if r != 0 => l.checked_div(r),
        BinaryOp::Mod if r != 0 => l.checked_rem(r),
        BinaryOp::BitAnd => Some(l & r),
        BinaryOp::BitOr => Some(l | r),
        BinaryOp::BitXor => Some(l ^ r),
        BinaryOp::ShiftLeft => u32::try_from(r).ok().and_then(|s| l.checked_shl(s)),
        BinaryOp::ShiftRight => u32::try_from(r).ok().and_then(|s| l.checked_shr(s)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use axle_hir::{HirType, HirTypeDef};

    /// Find the lowered `HirTypeDef::Enum` named `name`.
    fn enum_def<'a>(hir: &'a axle_hir::HirProgram, name: &str) -> &'a HirTypeDef {
        hir.types
            .iter()
            .find_map(|(_, def)| match def {
                HirTypeDef::Enum { name: n, .. } if n == name => Some(def),
                _ => None,
            })
            .unwrap_or_else(|| panic!("enum `{name}` not found in lowered program"))
    }

    fn variants(def: &HirTypeDef) -> &[axle_hir::HirEnumVariant] {
        match def {
            HirTypeDef::Enum { variants, .. } => variants,
            _ => panic!("expected an Enum HirTypeDef"),
        }
    }

    fn codes(errs: &[crate::error::SemanticError]) -> Vec<ErrorCode> {
        errs.iter().map(|e| e.code).collect()
    }

    /// No `: T` annotation defaults the backing type to `i32`.
    #[test]
    fn test_enum_no_backing_annotation_defaults_to_i32() {
        let src = "enum Color { Red, Green, Blue }\n";
        let hir = crate::tests::analyze_code(src).expect("plain enum compiles");
        let def = enum_def(&hir, "Color");
        match def {
            HirTypeDef::Enum { backing, .. } => assert_eq!(*backing, HirType::I32),
            _ => panic!("expected Enum"),
        }
    }

    /// `enum Color : i8 { … }` stamps the explicit backing type.
    #[test]
    fn test_enum_explicit_backing_type_is_stamped() {
        let src = "enum Color : i8 { Red, Green, Blue }\n";
        let hir = crate::tests::analyze_code(src).expect("i8-backed enum compiles");
        let def = enum_def(&hir, "Color");
        match def {
            HirTypeDef::Enum { backing, .. } => assert_eq!(*backing, HirType::I8),
            _ => panic!("expected Enum"),
        }
    }

    /// `Lo = 5, Mid, Hi` — an explicit first discriminant seeds the
    /// auto-increment counter for the following bare variants (6, 7),
    /// exactly the shape `discriminants_exhaustive.axle` exercises
    /// end-to-end.
    #[test]
    fn test_enum_auto_increment_follows_explicit_seed() {
        let src = "enum Level : i32 { Lo = 5, Mid, Hi }\n";
        let hir = crate::tests::analyze_code(src).expect("seeded auto-increment enum compiles");
        let vs = variants(enum_def(&hir, "Level"));
        let discs: Vec<(String, i64)> = vs
            .iter()
            .map(|v| (v.name.clone(), v.discriminant))
            .collect();
        assert_eq!(
            discs,
            vec![
                ("Lo".to_string(), 5),
                ("Mid".to_string(), 6),
                ("Hi".to_string(), 7),
            ]
        );
    }

    /// A constant-folded discriminant expression (`1 << 4`) resolves at
    /// lowering time, not just a bare literal.
    #[test]
    fn test_enum_const_folded_discriminant_expression() {
        let src = "enum Flags : i32 { A = 1 << 4, B }\n";
        let hir = crate::tests::analyze_code(src).expect("const-folded discriminant compiles");
        let vs = variants(enum_def(&hir, "Flags"));
        assert_eq!(vs[0].discriminant, 16);
        // `B` auto-increments off the folded value.
        assert_eq!(vs[1].discriminant, 17);
    }

    /// Two variants with the same *explicit* name collide — E0003, and
    /// sema keeps lowering (no panic) so downstream diagnostics still run.
    #[test]
    fn test_enum_duplicate_variant_name_reports_e0003() {
        let src = "enum Color { Red, Red }\n";
        let errs = crate::tests::analyze_code(src).expect_err("duplicate variant must be rejected");
        assert!(
            codes(&errs).contains(&ErrorCode::E0003),
            "expected E0003 in {errs:?}"
        );
    }

    /// Two variants that resolve to the same discriminant (one explicit,
    /// one auto-incremented into collision) are rejected — indistinguishable
    /// tags at runtime.
    #[test]
    fn test_enum_duplicate_discriminant_reports_e0001() {
        let src = "enum Color { Red = 1, Green = 1 }\n";
        let errs =
            crate::tests::analyze_code(src).expect_err("duplicate discriminant must be rejected");
        assert!(
            codes(&errs).contains(&ErrorCode::E0001),
            "expected E0001 in {errs:?}"
        );
    }

    /// A discriminant that does not fit the (narrow) backing type is
    /// rejected rather than silently truncated.
    #[test]
    fn test_enum_discriminant_out_of_range_for_backing_reports_e0001() {
        let src = "enum Small : i8 { Over = 200 }\n";
        let errs = crate::tests::analyze_code(src)
            .expect_err("out-of-range discriminant must be rejected");
        assert!(
            codes(&errs).contains(&ErrorCode::E0001),
            "expected E0001 in {errs:?}"
        );
    }

    /// A non-integer backing annotation (`string`) is rejected; the enum
    /// still lowers with the `i32` fallback so later passes don't cascade
    /// on a missing backing type.
    #[test]
    fn test_enum_non_integer_backing_reports_e0001_and_falls_back_to_i32() {
        let src = "enum Color : string { Red, Green }\n";
        let errs =
            crate::tests::analyze_code(src).expect_err("non-integer backing must be rejected");
        assert!(
            codes(&errs).contains(&ErrorCode::E0001),
            "expected E0001 in {errs:?}"
        );
    }

    /// A discriminant that is not a constant expression (calls a
    /// function) is rejected and falls back to the auto-increment value
    /// rather than poisoning the enum.
    #[test]
    fn test_enum_non_const_discriminant_reports_e0001() {
        let src = "\
fn compute() : i32 { return 7; }\n\
enum Color { Red = compute(), Green }\n\
";
        let errs =
            crate::tests::analyze_code(src).expect_err("non-const discriminant must be rejected");
        assert!(
            codes(&errs).contains(&ErrorCode::E0001),
            "expected E0001 in {errs:?}"
        );
    }

    /// A scalar-payload variant is accepted (no diagnostic) — the
    /// baseline `is_supported_payload` must not reject the common case.
    #[test]
    fn test_enum_scalar_payload_variant_is_silent() {
        let src = "enum Shape { Circle(i32), Square(i32) }\n";
        let hir = crate::tests::analyze_code(src);
        assert!(
            hir.is_ok(),
            "scalar payload enum must compile, got {:?}",
            hir.err()
        );
    }
}
