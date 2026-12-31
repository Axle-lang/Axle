//! Class-side queries on [`HirProgram`] — the taxonomy questions an analysis
//! asks of the type table before it can trust a field key.
//!
//! Entry: the frozen type and function tables. Exit: sets and iterators over
//! the class-like definitions. Nothing here mutates, and nothing here decides
//! anything about a *field* — the shape questions live on
//! [`HirTypeDef`](crate::program::HirTypeDef) itself.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{BoundedWindow, HirType};

use crate::program::{HirFunction, HirProgram, HirTypeDef};

impl HirProgram {
    /// Every class-like definition, with its id — [`HirTypeDef::Class`] and
    /// its structural twin [`HirTypeDef::Exception`], the two shapes that
    /// carry a base and a field list.
    ///
    /// The shape a pass walking the type table wants: `types` holds structs,
    /// traits, enums and aliases too, and a pass that spelled the filter
    /// itself would also be spelling which variants count — a decision that
    /// belongs here, beside the taxonomy.
    pub fn class_like(&self) -> impl Iterator<Item = (TypeId, &HirTypeDef)> {
        self.types
            .iter()
            .filter(|(_, def)| def.class_fields().is_some())
            .map(|(id, def)| (*id, def))
    }

    /// The window the field numbered `index` of the struct or class `origin`
    /// declares (`HirFieldExpr { index, origin }` names a read this way), `None`
    /// for a type with no such field, a definition still reserved, or a field
    /// whose type carries no window.
    ///
    /// Reads the declaration, never a value: a window is a premise a read of
    /// the slot may take because every store into it went through a checked
    /// narrowing, and an inverted declaration (`lo > hi`) is still returned as
    /// written, for the kernel's `BoundedWindow::window` to refuse.
    pub fn field_window(&self, origin: TypeId, index: FieldIndex) -> Option<BoundedWindow> {
        let def = self.resolved_def(origin)?;
        def.declared_fields()
            .get(index.index())?
            .ty
            .declared_window()
    }

    /// The ids of every class named as somebody's base.
    ///
    /// An object seen as one of these may be of a class with more fields. Its methods
    /// are still the ones the static type names: only a trait slot dispatches on the
    /// object. Answered as a set because that is how the question is asked: *is this one*.
    pub fn base_class_ids(&self) -> HashSet<TypeId> {
        self.class_like()
            .filter_map(|(_, def)| def.base_class())
            .collect()
    }

    /// The class of the frame of every lowered machine.
    ///
    /// A frame stands in the type table like a class its author wrote, and is not
    /// one: its fields are the parameters and the locals of a function that waits,
    /// and the coroutine runtime reads its layout.
    pub fn machine_frames(&self) -> HashSet<TypeId> {
        self.functions
            .iter()
            .filter_map(HirFunction::machine_frame)
            .collect()
    }

    /// The ids of every class owning at least one function whose body is not
    /// in the HIR — a native shim, whose stores no walk of this program can
    /// see. An analysis that must observe every write to a class's fields
    /// has to drop such a class whole.
    ///
    /// Keyed on the property (`kind.class()` plus `is_native`) rather than on
    /// the class's `methods` list, which is one spelling of where such a
    /// function is registered: a constructor, a destructor and a method all
    /// answer the same `kind.class()`.
    pub fn classes_with_a_native_fn(&self) -> HashSet<TypeId> {
        self.functions
            .iter()
            .filter(|f| f.is_native)
            .filter_map(|f| f.kind.class())
            .collect()
    }

    /// The ids of every class a function whose body is not in the HIR can
    /// reach — named anywhere in its signature, at any depth.
    ///
    /// [`Self::classes_with_a_native_fn`] answers the *method* channel: the
    /// class owns the shim, so `kind.class()` names it. This answers the
    /// other one, and it is the one a `kind.class()` lookup cannot see —
    /// `extern "C" fn reset(b : Box) : void` owns nothing, and its body is
    /// free to replace `b`'s every field. An analysis that must observe every
    /// write to a class's fields has to drop such a class whole, exactly as it
    /// drops one owning a shim.
    ///
    /// A native's *return* type counts as much as a parameter: handing an
    /// instance back is handing out a reference the callee may keep.
    pub fn classes_reachable_from_a_native_fn(&self) -> HashSet<TypeId> {
        let mut out = HashSet::new();
        for f in self.functions.iter().filter(|f| f.is_native) {
            for p in &f.params {
                p.ty.collect_class_ids(&mut out);
            }
            f.return_type.collect_class_ids(&mut out);
        }
        out
    }

    /// `true` when `ty` still depends on a type parameter — named outright, or
    /// reached through a generic instantiation applied to one (see
    /// [`Self::class_is_abstract_instance`]).
    ///
    /// Asked of the program rather than of the type because a `User(id)` does
    /// not carry its arguments: whether `Wrapper<T>` is still open is a fact of
    /// the definition `id` names.
    pub fn type_is_abstract(&self, ty: &HirType) -> bool {
        if ty.contains_type_param() {
            return true;
        }
        let mut classes = HashSet::new();
        ty.collect_class_ids(&mut classes);
        classes
            .into_iter()
            .any(|id| self.class_is_abstract_instance(id))
    }

    /// `true` when `id` still waits for its type arguments: a generic template
    /// (`Box<T>` as declared), or an abstract instance of one
    /// ([`Self::class_is_abstract_instance`]).
    ///
    /// No value has such a type and none of its bodies is emitted, so a table
    /// of what runs, or a teardown, must leave it out.
    pub fn is_open_generic(&self, id: TypeId) -> bool {
        let is_template = match self.try_type_def(id) {
            Some(HirTypeDef::Class {
                type_params,
                type_args,
                ..
            }) => !type_params.is_empty() && type_args.is_empty(),
            Some(HirTypeDef::Struct { type_params, .. }) => !type_params.is_empty(),
            Some(
                HirTypeDef::Exception { .. }
                | HirTypeDef::Trait { .. }
                | HirTypeDef::Enum { .. }
                | HirTypeDef::Alias { .. },
            )
            | None => false,
        };
        is_template || self.class_is_abstract_instance(id)
    }

    /// `true` when `id` is a generic instantiation applied to a type parameter
    /// of the template that names it — `Wrapper<T>` written inside `Box<T>`.
    ///
    /// Such an instance is typed in its enclosing template's parameter space, so
    /// it has no layout and no emitted body: it stands for the concrete
    /// instantiation each instance of the enclosing template resolves it to.
    /// Closed over nested applications, so `Wrapper<Pair<T, T>>` answers `true`
    /// through its argument.
    pub fn class_is_abstract_instance(&self, id: TypeId) -> bool {
        match self.try_type_def(id) {
            Some(HirTypeDef::Class { type_args, .. }) => {
                type_args.iter().any(|arg| self.type_is_abstract(arg))
            }
            Some(
                HirTypeDef::Exception { .. }
                | HirTypeDef::Struct { .. }
                | HirTypeDef::Trait { .. }
                | HirTypeDef::Enum { .. }
                | HirTypeDef::Alias { .. },
            )
            | None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::ParamId;
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::positions::TypeParamIndex;
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::HirFunctionKind;

    use super::*;
    use crate::program::{ClassFacts, HirField, HirFunction};
    use crate::stmt::HirBlock;

    fn dyn_arr() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
    }

    fn field(name: &str) -> HirField {
        HirField {
            name: name.to_string(),
            ty: dyn_arr(),
            span: Span::dummy(),
            visibility: Visibility::Public,
        }
    }

    fn class(name: &str, base: Option<TypeId>, fields: Vec<HirField>) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.to_string(),
            base,
            traits: Vec::new(),
            fields,
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            facts: ClassFacts::default(),
            span: Span::dummy(),
        }
    }

    /// A program with a root class, a subclass, an exception, an alias and an
    /// enum — one of every shape the taxonomy has to tell apart.
    fn fixture() -> (HirProgram, TypeId, TypeId, TypeId) {
        let mut p = HirProgram::new();
        let root = p.push_type(class("Rows", None, vec![field("data")]));
        let sub = p.push_type(class("Wide", Some(root), Vec::new()));
        let exc = p.push_type(HirTypeDef::Exception {
            name: "Boom".into(),
            base: None,
            traits: Vec::new(),
            fields: vec![field("payload")],
            methods: Vec::new(),
            span: Span::dummy(),
        });
        p.push_type(HirTypeDef::Alias {
            name: "Int".into(),
            target: HirType::I32,
            span: Span::dummy(),
        });
        p.push_type(HirTypeDef::Enum {
            name: "Colour".into(),
            backing: HirType::I32,
            variants: Vec::new(),
            traits: Vec::new(),
            methods: Vec::new(),
            span: Span::dummy(),
        });
        (p, root, sub, exc)
    }

    /// `class_like` is the shape filter: a class and an exception carry a
    /// field list and a base, an alias and an enum carry neither, and a pass
    /// that walked `types` raw would have to say so itself.
    #[test]
    fn test_class_like_yields_classes_and_exceptions_only() {
        let (p, root, sub, exc) = fixture();
        let ids: Vec<TypeId> = p.class_like().map(|(id, _)| id).collect();
        assert_eq!(ids, vec![root, sub, exc]);
    }

    /// Only the class somebody extends is a base. The subclass is not one,
    /// and neither is a class nobody extends — the distinction a field key
    /// keyed on the receiver's static type depends on.
    #[test]
    fn test_base_class_ids_names_the_extended_class_only() {
        let (p, root, sub, exc) = fixture();
        let bases = p.base_class_ids();
        assert!(bases.contains(&root));
        assert!(!bases.contains(&sub));
        assert!(!bases.contains(&exc));
        assert_eq!(bases.len(), 1);
    }

    /// A class owning a bodiless function is opaque to any walk of this
    /// program; one owning only ordinary functions is not. The verdict is
    /// keyed on `is_native` and `kind.class()`, so a constructor, a
    /// destructor and a method all reach it.
    #[test]
    fn test_classes_with_a_native_fn_names_the_owner_of_a_bodiless_function() {
        let (mut p, root, sub, _) = fixture();
        p.push_function(HirFunction {
            name: "shim".into(),
            kind: HirFunctionKind::Method {
                class: root,
                self_param: ParamId::new(0),
            },
            is_native: true,
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        });
        p.push_function(HirFunction {
            name: "ordinary".into(),
            kind: HirFunctionKind::Method {
                class: sub,
                self_param: ParamId::new(0),
            },
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        });
        let opaque = p.classes_with_a_native_fn();
        assert!(opaque.contains(&root));
        assert!(!opaque.contains(&sub));
    }

    /// The two shape questions answer for the same two variants and `None`
    /// for the rest — a caller that read one and matched on the other would
    /// be reading two different taxonomies.
    #[test]
    fn test_class_fields_and_base_class_answer_for_the_same_shapes() {
        let (p, root, sub, exc) = fixture();
        assert_eq!(p.type_def(root).class_fields().map(<[_]>::len), Some(1));
        assert_eq!(p.type_def(sub).base_class(), Some(root));
        assert_eq!(p.type_def(exc).class_fields().map(<[_]>::len), Some(1));
        assert_eq!(p.type_def(exc).base_class(), None);

        // An alias and an enum answer `None` to both: a shape carrying no
        // field list carries no base either, which is what lets `class_like`
        // filter on one of the two and mean both.
        let taxonomy_agrees = p
            .types
            .iter()
            .filter(|(_, def)| def.class_fields().is_none())
            .all(|(_, def)| def.base_class().is_none());
        assert!(taxonomy_agrees);
    }

    fn instance_of(template: TypeId, arg: HirType) -> HirTypeDef {
        HirTypeDef::Class {
            name: "Wrapper<arg>".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: vec![arg],
            template_id: Some(template),
            facts: ClassFacts::default(),
            span: Span::dummy(),
        }
    }

    /// An instance applied to a parameter is abstract, one applied to a ground
    /// type is not, and the verdict follows a nested application — the shape a
    /// `User(id)` hides, since it carries no arguments of its own.
    #[test]
    fn test_class_is_abstract_instance_follows_nested_applications() {
        let (mut p, root, _, _) = fixture();
        let open = p.push_type(instance_of(
            root,
            HirType::TypeParam(TypeParamIndex::new(0)),
        ));
        let ground = p.push_type(instance_of(root, HirType::I32));
        let nested = p.push_type(instance_of(
            root,
            HirType::HeapOwned(Box::new(HirType::User(open))),
        ));
        assert!(p.class_is_abstract_instance(open));
        assert!(!p.class_is_abstract_instance(ground));
        assert!(p.class_is_abstract_instance(nested));
        assert!(!p.class_is_abstract_instance(root));
    }

    /// A template and an abstract instance both wait for arguments; a plain
    /// class and an instance over a ground type do not.
    #[test]
    fn test_is_open_generic_covers_a_template_and_its_abstract_instance() {
        let (mut p, root, _, _) = fixture();
        let HirTypeDef::Class {
            name,
            fields,
            methods,
            span,
            ..
        } = p.type_def(root).clone()
        else {
            panic!("the fixture's root is a class");
        };
        let template = p.push_type(HirTypeDef::Class {
            name,
            base: None,
            traits: Vec::new(),
            fields,
            methods,
            type_params: vec!["T".into()],
            type_args: Vec::new(),
            template_id: None,
            facts: ClassFacts::default(),
            span,
        });
        let abstract_instance = p.push_type(instance_of(
            template,
            HirType::TypeParam(TypeParamIndex::new(0)),
        ));
        let ground = p.push_type(instance_of(template, HirType::I32));

        assert!(p.is_open_generic(template));
        assert!(p.is_open_generic(abstract_instance));
        assert!(!p.is_open_generic(ground));
        assert!(!p.is_open_generic(root));
    }

    /// A type is abstract through a bare parameter and through a class that is
    /// itself an open instance, but not through a ground one.
    #[test]
    fn test_type_is_abstract_sees_through_an_open_instance() {
        let (mut p, root, _, _) = fixture();
        let open = p.push_type(instance_of(
            root,
            HirType::TypeParam(TypeParamIndex::new(1)),
        ));
        let ground = p.push_type(instance_of(root, HirType::I64));
        assert!(p.type_is_abstract(&HirType::TypeParam(TypeParamIndex::new(0))));
        assert!(p.type_is_abstract(&HirType::HeapOwned(Box::new(HirType::User(open)))));
        assert!(!p.type_is_abstract(&HirType::HeapOwned(Box::new(HirType::User(ground)))));
    }

    fn bounded_field(name: &str, window: BoundedWindow) -> HirField {
        HirField {
            ty: HirType::bounded(HirType::I32, window),
            ..field(name)
        }
    }

    /// A bounded field answers its declared window, a plain field answers
    /// `None`, and an index past the list answers `None`.
    #[test]
    fn test_field_window_reads_the_declared_window_of_a_class_field() {
        let window = BoundedWindow { lo: 0, hi: 27 };
        let mut p = HirProgram::new();
        let id = p.push_type(class(
            "Cell",
            None,
            vec![bounded_field("slot", window), field("data")],
        ));
        assert_eq!(p.field_window(id, FieldIndex::new(0)), Some(window));
        assert_eq!(p.field_window(id, FieldIndex::new(1)), None);
        assert_eq!(p.field_window(id, FieldIndex::new(2)), None);
    }

    /// A struct's fields carry windows too, and a type that declares no
    /// storage (an enum) or is not in the table answers `None`.
    #[test]
    fn test_field_window_struct_and_non_aggregate_ids() {
        let window = BoundedWindow { lo: 1, hi: 8 };
        let (mut p, ..) = fixture();
        let point = p.push_type(HirTypeDef::Struct {
            name: "Point".into(),
            fields: vec![bounded_field("x", window)],
            traits: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
        });
        let enum_id = TypeId::new(4);
        assert_eq!(p.field_window(point, FieldIndex::new(0)), Some(window));
        assert_eq!(p.field_window(enum_id, FieldIndex::new(0)), None);
        assert_eq!(p.field_window(TypeId::new(9_999), FieldIndex::new(0)), None);
    }

    /// A class and its subclass may be one object, and so is a class with
    /// itself; two unrelated class-like types may not.
    #[test]
    fn test_may_be_one_object_follows_the_base_chain() {
        let (p, root, sub, exc) = fixture();
        assert!(p.may_be_one_object(root, sub));
        assert!(p.may_be_one_object(sub, root));
        assert!(p.may_be_one_object(root, root));
        assert!(!p.may_be_one_object(root, exc));
        assert!(!p.may_be_one_object(exc, sub));
    }

    /// A trait-typed name may hold an object of any class that declares
    /// it, whatever its bases, so a trait is never told apart from a class;
    /// nor is a type the program does not hold. Reddens when only the base
    /// chain is asked: a store through a class-typed alias then spared the
    /// relations of a trait-typed name holding the same object.
    #[test]
    fn test_may_be_one_object_answers_true_for_a_trait_or_an_unknown_type() {
        let (mut p, root, _, exc) = fixture();
        let shape = p.push_type(HirTypeDef::Trait {
            name: "Shape".into(),
            type_params: Vec::new(),
            methods: Vec::new(),
            extends: Vec::new(),
            span: Span::dummy(),
        });
        assert!(p.may_be_one_object(root, shape));
        assert!(p.may_be_one_object(shape, exc));
        let absent = TypeId::new(9_999);
        assert!(p.may_be_one_object(root, absent));
    }

    /// A struct is a value: no class, exception or other struct shares its
    /// storage. Reddens when a value type is read as undecided: a store into
    /// a struct element of a map's array then erased the map's own relations.
    #[test]
    fn test_may_be_one_object_a_struct_shares_no_object_with_another_type() {
        let (mut p, root, _, exc) = fixture();
        let point = p.push_type(HirTypeDef::Struct {
            name: "Point".into(),
            fields: Vec::new(),
            traits: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
        });
        assert!(!p.may_be_one_object(point, root));
        assert!(!p.may_be_one_object(exc, point));
        assert!(p.may_be_one_object(point, point));
    }

    /// A struct a trait-typed name holds is a copy of it, so the value row wins
    /// over the trait row: a store through the trait-typed name never reaches
    /// the struct's own storage.
    #[test]
    fn test_may_be_one_object_a_struct_held_as_a_trait_is_a_copy() {
        let (mut p, _, _, _) = fixture();
        let shape = p.push_type(HirTypeDef::Trait {
            name: "Shape".into(),
            type_params: Vec::new(),
            methods: Vec::new(),
            extends: Vec::new(),
            span: Span::dummy(),
        });
        let point = p.push_type(HirTypeDef::Struct {
            name: "Point".into(),
            fields: Vec::new(),
            traits: vec![shape],
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
        });
        assert!(!p.may_be_one_object(point, shape));
        assert!(!p.may_be_one_object(shape, point));
    }
}
