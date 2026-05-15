//! AST type declarations → `HirTypeDef`.
//!
//! Handles `StructDecl`, `ClassDecl`, `InterfaceDecl`, `EnumDecl`,
//! `TypeAliasDecl`. The `TypeId` for each definition is allocated
//! by `build_hir`'s pre-pass; these converters receive both the
//! AST declaration and the id its stub already occupies, so the
//! returned `HirTypeDef` can be slotted in by index.

use super::ctx::{FieldLayoutEntry, LowerCtx, MethodEntry};
use super::types::resolve_type;
use crate::error::SemanticError;
use axle_ast::declaration::{
    ClassDecl, ClassMember, EnumDecl, InterfaceDecl, StructDecl, StructField, TypeAliasDecl,
};
use axle_diagnostics::Span;
use axle_hir::{
    naming, FunctionId, HirEnumVariant, HirField, HirInterfaceMethod, HirParameter, HirTypeDef,
    MethodId, TypeId,
};

pub fn struct_def(ctx: &mut LowerCtx, id: TypeId, decl: &StructDecl, span: Span) -> HirTypeDef {
    let fields: Vec<HirField> = decl
        .fields
        .iter()
        .map(|f| lower_field(ctx, f, span))
        .collect();
    // Capture per-field visibility from the AST so
    // `access::field_access` can enforce the visibility rules.
    let layout: Vec<FieldLayoutEntry> = decl
        .fields
        .iter()
        .zip(&fields)
        .map(|(ast_field, hir_field)| FieldLayoutEntry {
            name: hir_field.name.clone(),
            ty: hir_field.ty.clone(),
            visibility: ast_field.visibility,
        })
        .collect();
    record_field_layout_with_vis(ctx, id, layout);
    // On a miss we emit the diagnostic but skip the entry — no
    // `TypeId::new(0)` sentinel leaks into the `implements` list
    // where it would silently reference whichever type owns slot 0.
    let implements = decl
        .implements
        .iter()
        .filter_map(|name| match ctx.naming.ids.lookup_type(name) {
            Some(id) => Some(id),
            None => {
                ctx.err(SemanticError::undefined_type(name, span));
                None
            }
        })
        .collect();
    HirTypeDef::Struct {
        name: decl.name.clone(),
        fields,
        implements,
    }
}

pub fn class_def(ctx: &mut LowerCtx, id: TypeId, decl: &ClassDecl, span: Span) -> HirTypeDef {
    let members = lower_class_members(ctx, decl, span);

    // Resolve inheritance *before* recording the field layout so we can
    // prepend the base's fields when the derived class has none of its own.
    // Resolving the base may lazily synthesise a stdlib class — that's fine
    // since only the base's layout matters here, not the current class's.
    let (base, interfaces) = lower_class_inheritance(ctx, decl, span);

    let (fields, layout) = if members.fields.is_empty() {
        if let Some(base_id) = base {
            prepend_base_fields(ctx, base_id, members.fields, members.layout)
        } else {
            (members.fields, members.layout)
        }
    } else {
        (members.fields, members.layout)
    };

    record_field_layout_with_vis(ctx, id, layout);
    ctx.naming
        .sigs
        .method_tables
        .insert(id, members.method_table);
    ctx.naming.sigs.class_type_ids.insert(id);

    let type_params: Vec<String> = decl.generic_params.iter().map(|p| p.name.clone()).collect();
    HirTypeDef::Class {
        name: decl.name.clone(),
        is_abstract: decl.is_abstract,
        base,
        interfaces,
        fields,
        methods: members.method_ids,
        type_params,
        // User-declared classes start as templates: no concrete
        // instantiation, no template id. Sema's instantiation pass
        // (`stdlib_class::instantiate`) clones them with these two
        // fields populated when `Foo<i32>` is referenced.
        type_args: Vec::new(),
        template_id: None,
    }
}

/// Prepend the immediate base-class fields to `own_fields`/`own_layout`
/// so derived-class instances with no own fields can access inherited ones.
///
/// Uses the layout table (not the HIR program's type vec) to get visibility
/// data for access checks. Returns the inputs unmodified if the base has no
/// registered layout yet (forward declaration, circular reference, etc.).
fn prepend_base_fields(
    ctx: &LowerCtx,
    base_id: TypeId,
    own_fields: Vec<HirField>,
    own_layout: Vec<FieldLayoutEntry>,
) -> (Vec<HirField>, Vec<FieldLayoutEntry>) {
    let Some(base_layout) = ctx.naming.sigs.field_layouts.get(&base_id) else {
        return (own_fields, own_layout);
    };
    if base_layout.is_empty() {
        return (own_fields, own_layout);
    }
    let inherited_span = Span::new(0, 0);
    let mut fields = Vec::with_capacity(base_layout.len() + own_fields.len());
    let mut layout = Vec::with_capacity(base_layout.len() + own_layout.len());
    for entry in base_layout {
        fields.push(HirField {
            name: entry.name.clone(),
            ty: entry.ty.clone(),
            span: inherited_span,
        });
        layout.push(entry.clone());
    }
    fields.extend(own_fields);
    layout.extend(own_layout);
    (fields, layout)
}

/// Walk every member of a class declaration and split into:
/// - the field layout (HirField + visibility for access checks),
/// - the method id list (in declaration order),
/// - the per-class method table mapping method name → (id, fn).
///
/// Each method/ctor/dtor reference looks up the placeholder id
/// reserved by pass 1; a missed lookup emits `E0014` (pre-pass
/// missing) and skips the member rather than poisoning later
/// dispatch.
/// Aggregated output of `lower_class_members`. The four fields are
/// returned together so the caller can install the class's HIR
/// def + the matching layout/method tables in one go.
struct LoweredClassMembers {
    fields: Vec<HirField>,
    layout: Vec<FieldLayoutEntry>,
    method_ids: Vec<FunctionId>,
    method_table: std::collections::HashMap<String, Vec<MethodEntry>>,
}

fn lower_class_members(ctx: &mut LowerCtx, decl: &ClassDecl, span: Span) -> LoweredClassMembers {
    let mut fields: Vec<HirField> = Vec::new();
    let mut layout: Vec<FieldLayoutEntry> = Vec::new();
    let mut method_ids: Vec<FunctionId> = Vec::new();
    let mut method_table: std::collections::HashMap<String, Vec<MethodEntry>> =
        std::collections::HashMap::new();

    for member in &decl.members {
        match member {
            ClassMember::Field(f) => {
                let hir_field = lower_field(ctx, f, span);
                layout.push(FieldLayoutEntry {
                    name: hir_field.name.clone(),
                    ty: hir_field.ty.clone(),
                    visibility: f.visibility,
                });
                fields.push(hir_field);
            }
            ClassMember::Method(m) => {
                let key = naming::qualify(&decl.name, &m.name);
                register_class_method(ctx, &key, &m.name, span, &mut method_ids, &mut method_table);
            }
            ClassMember::Constructor(_) => {
                let key = axle_hir::naming::ctor_of(&decl.name);
                let display_key = format!("constructor `{}`", key);
                register_class_member_fn(
                    ctx,
                    &key,
                    &display_key,
                    axle_hir::naming::CTOR_NAME,
                    span,
                    &mut method_ids,
                    &mut method_table,
                );
            }
            ClassMember::Destructor(_) => {
                let key = naming::dtor_of(&decl.name);
                let display_key = format!("destructor `{}`", key);
                register_class_member_fn(
                    ctx,
                    &key,
                    &display_key,
                    naming::DTOR_NAME,
                    span,
                    &mut method_ids,
                    &mut method_table,
                );
            }
        }
    }

    LoweredClassMembers {
        fields,
        layout,
        method_ids,
        method_table,
    }
}

/// Resolve `decl.base_class` and `decl.interfaces` to concrete
/// `TypeId`s via the `IdTable`. Unknown names silently drop —
/// the duplicate diagnostic would have already fired during
/// preregister; emitting again here would double-report.
fn lower_class_inheritance(
    ctx: &mut LowerCtx,
    decl: &ClassDecl,
    span: Span,
) -> (Option<TypeId>, Vec<TypeId>) {
    let base = decl
        .base_class
        .as_ref()
        .and_then(|t| resolve_inherited_type(ctx, t, span));
    let interfaces = decl
        .interfaces
        .iter()
        .filter_map(|t| resolve_inherited_type(ctx, t, span))
        .collect();
    (base, interfaces)
}

/// Resolve a base-class / interface reference to a registered
/// `TypeId`. An unnamed (e.g. structural / tuple / function) base
/// pushes E0001 and an unknown named base pushes E0014; both return
/// `None` so the caller keeps walking the rest of the inheritance
/// list without poisoning the HIR.
fn resolve_inherited_type(
    ctx: &mut LowerCtx,
    ty: &axle_ast::AxleType,
    span: Span,
) -> Option<TypeId> {
    let Some(name) = as_named(ty) else {
        ctx.err(SemanticError::type_mismatch(
            "class base must be a named type (interfaces or classes)",
            span,
        ));
        return None;
    };
    if let Some(id) = ctx.naming.ids.lookup_type(name) {
        return Some(id);
    }
    // Stdlib `.axle` sources can extend classes that live in
    // sibling modules — e.g. `class IOException extends Exception`
    // where `Exception` is declared in `runtime/lang`. The full
    // resolution table isn't available during single-module sema
    // (each stdlib file is analysed in isolation), so under
    // `is_stdlib_module` we silently drop unknown bases rather
    // than throwing E0014. The codegen pass that materialises the
    // class layout sees the merged metadata and binds the parent
    // properly there.
    if ctx.is_stdlib_module {
        return None;
    }
    // User code path: lazy-synthesise the stdlib class so user
    // declarations like `class MyError extends Exception { ... }`
    // resolve without an explicit `use std::lang::Exception;`.
    // `find_class_any_module` is the gate — interfaces / enums
    // fall through silently and the E0014 below fires.
    if ctx.stdlib_meta.find_class_any_module(name).is_some() {
        super::stdlib_class::synthesize(ctx, name, span);
        if let Some(id) = ctx.naming.ids.lookup_type(name) {
            return Some(id);
        }
    }
    ctx.err(SemanticError::undefined_type(name, span));
    None
}

/// Body shared by Method / Constructor / Destructor registration
/// — look up the pre-reserved `FunctionId`, append it to the
/// method id list, and bind it in the method table under
/// `table_key`. On a miss, emit `pre_pass_missing(display_key)`
/// and skip the member.
fn register_class_member_fn(
    ctx: &mut LowerCtx,
    lookup_key: &str,
    display_key: &str,
    table_key: &str,
    span: Span,
    method_ids: &mut Vec<FunctionId>,
    method_table: &mut std::collections::HashMap<String, Vec<MethodEntry>>,
) {
    let Some(fn_id) = ctx.naming.ids.lookup_function(lookup_key) else {
        ctx.err(SemanticError::pre_pass_missing(display_key, span));
        return;
    };
    let meth_id = MethodId::new(method_ids.len() as u32);
    method_ids.push(fn_id);
    method_table
        .entry(table_key.to_string())
        .or_default()
        .push(MethodEntry {
            method: meth_id,
            function: fn_id,
        });
}

/// Method-specific wrapper around [`register_class_member_fn`] —
/// the display message format and table key both derive from the
/// method's own name.
fn register_class_method(
    ctx: &mut LowerCtx,
    lookup_key: &str,
    method_name: &str,
    span: Span,
    method_ids: &mut Vec<FunctionId>,
    method_table: &mut std::collections::HashMap<String, Vec<MethodEntry>>,
) {
    let display_key = format!("class method `{}`", lookup_key);
    register_class_member_fn(
        ctx,
        lookup_key,
        &display_key,
        method_name,
        span,
        method_ids,
        method_table,
    );
}

/// Record the per-type field layout (name, HIR type, visibility)
/// so access checks and codegen can look up fields by TypeId.
/// Called from `struct_def` / `class_def` once the AST source is
/// aligned with the lowered HIR fields.
fn record_field_layout_with_vis(ctx: &mut LowerCtx, id: TypeId, entries: Vec<FieldLayoutEntry>) {
    ctx.naming.sigs.field_layouts.insert(id, entries);
}

pub fn interface_def(ctx: &mut LowerCtx, decl: &InterfaceDecl, _span: Span) -> HirTypeDef {
    let methods = decl
        .methods
        .iter()
        .map(|m| {
            let params: Vec<HirParameter> = m
                .params
                .iter()
                .map(|p| HirParameter {
                    id: ctx.alloc_param_id(),
                    name: p.name.clone(),
                    ty: resolve_type(ctx, &p.param_type, p.span),
                    ownership: p.ownership,
                    span: p.span,
                    noalias: false,
                    slot_class: axle_hir::SlotClass::default(),
                    abi_attrs: axle_hir::ParamAbiAttrs::default(),
                })
                .collect();
            let return_type = resolve_type(ctx, &m.return_type, m.span);
            let throws = m
                .throws
                .iter()
                .map(|t| resolve_type(ctx, t, m.span))
                .collect();
            HirInterfaceMethod {
                name: m.name.clone(),
                params,
                return_type,
                throws,
                span: m.span,
            }
        })
        .collect();
    let extends = decl
        .extends
        .iter()
        .filter_map(|t| match resolve_type(ctx, t, _span) {
            axle_hir::HirType::User(id) => Some(id),
            _ => None,
        })
        .collect();
    HirTypeDef::Interface {
        name: decl.name.clone(),
        methods,
        extends,
    }
}

pub fn enum_def(ctx: &mut LowerCtx, decl: &EnumDecl, _span: Span) -> HirTypeDef {
    // Diagnose duplicate variant names. Without this `scoped_path`
    // would silently bind to the first occurrence and the others
    // become unreachable.
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for v in &decl.variants {
        if !seen.insert(v.name.as_str()) {
            ctx.err(SemanticError::duplicate_enum_variant(
                &decl.name, &v.name, v.span,
            ));
        }
    }
    let variants = decl
        .variants
        .iter()
        .map(|v| HirEnumVariant {
            name: v.name.clone(),
            fields: v
                .fields
                .iter()
                .map(|t| resolve_type(ctx, t, v.span))
                .collect(),
            span: v.span,
        })
        .collect();
    HirTypeDef::Enum {
        name: decl.name.clone(),
        variants,
    }
}

pub fn alias_def(ctx: &mut LowerCtx, decl: &TypeAliasDecl, span: Span) -> HirTypeDef {
    HirTypeDef::Alias {
        name: decl.name.clone(),
        target: resolve_type(ctx, &decl.target, span),
    }
}

fn lower_field(ctx: &mut LowerCtx, f: &StructField, _span: Span) -> HirField {
    HirField {
        name: f.name.clone(),
        ty: resolve_type(ctx, &f.field_type, f.span),
        span: f.span,
    }
}

fn as_named(t: &axle_ast::AxleType) -> Option<&str> {
    match t {
        axle_ast::AxleType::Named { name, .. } => Some(name),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::declaration::{EnumVariant, Mutability, StructField};
    // `Visibility` is re-exported from `axle_ast::declaration`.
    use axle_ast::declaration::Visibility;
    use axle_ast::AxleType;
    use axle_hir::HirType;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn field(name: &str, ty: AxleType) -> StructField {
        StructField {
            name: name.into(),
            field_type: ty,
            annotations: vec![],
            visibility: Visibility::Public,
            is_shared: false,
            mutability: Mutability::Mutable,
            is_volatile: false,
            span: sp(),
        }
    }

    #[test]
    fn struct_with_two_fields_records_layout() {
        let mut ctx = LowerCtx::new();
        let decl = StructDecl {
            name: "Point".into(),
            fields: vec![field("x", AxleType::I32), field("y", AxleType::I32)],
            methods: vec![],
            generic_params: vec![],
            implements: vec![],
        };
        let id = TypeId::new(3);
        let def = struct_def(&mut ctx, id, &decl, sp());
        let HirTypeDef::Struct { name, fields, .. } = def else {
            panic!();
        };
        assert_eq!(name, "Point");
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].ty, HirType::I32);
        // Layout registered under `id`.
        let layout = ctx.naming.sigs.field_layouts.get(&id).unwrap();
        assert_eq!(layout.len(), 2);
        assert_eq!(layout[0].name, "x");
        assert_eq!(layout[1].name, "y");
    }

    #[test]
    fn enum_with_variants() {
        let mut ctx = LowerCtx::new();
        let decl = EnumDecl {
            name: "Color".into(),
            variants: vec![
                EnumVariant {
                    name: "Red".into(),
                    fields: vec![],
                    span: sp(),
                },
                EnumVariant {
                    name: "Rgb".into(),
                    fields: vec![AxleType::I32, AxleType::I32, AxleType::I32],
                    span: sp(),
                },
            ],
        };
        let def = enum_def(&mut ctx, &decl, sp());
        let HirTypeDef::Enum { variants, .. } = def else {
            panic!();
        };
        assert_eq!(variants.len(), 2);
        assert_eq!(variants[1].fields.len(), 3);
    }

    #[test]
    fn alias_resolves_target() {
        let mut ctx = LowerCtx::new();
        let decl = TypeAliasDecl {
            name: "Word".into(),
            target: AxleType::I32,
        };
        let def = alias_def(&mut ctx, &decl, sp());
        let HirTypeDef::Alias { target, .. } = def else {
            panic!();
        };
        assert_eq!(target, HirType::I32);
    }
}
