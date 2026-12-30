//! A generic class that names another generic class on its own type parameter
//! (`Wrapper<T>` written inside `Box<T>`).
//!
//! The inner application is an abstract instance while `Box<T>` is lowered, and
//! each instantiation of `Box` rebinds it to the concrete instance its own
//! arguments determine (`Box<i32>` → `Wrapper<i32>`). These tests read the
//! instantiated program: which instances exist, what their fields and bodies
//! name, and that no emitted body still names a class that has no layout.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use super::{analyze_code_recovering, analyze_code_uninlined, user_fn};

const WRAPPER: &str = "\
class Wrapper<T> {
    value : T;
    Wrapper(value : T) {
        self.value = value;
    }
    pub fn get(self) : T {
        return self.value;
    }
}
";

/// `WRAPPER` followed by `rest`.
fn with_wrapper(rest: &str) -> String {
    format!("{WRAPPER}{rest}")
}

/// The id and definition of the type whose declared name is `name`.
fn type_named<'a>(program: &'a HirProgram, name: &str) -> Option<(TypeId, &'a HirTypeDef)> {
    program
        .types
        .iter()
        .find(|(_, def)| def.name() == name)
        .map(|(id, def)| (*id, def))
}

fn id_of(program: &HirProgram, name: &str) -> TypeId {
    type_named(program, name)
        .unwrap_or_else(|| panic!("no type named `{name}` in the instantiated program"))
        .0
}

/// The field types of the type named `name`.
fn field_types(program: &HirProgram, name: &str) -> Vec<HirType> {
    let (_, def) = type_named(program, name).expect("the instance exists");
    def.class_fields()
        .expect("the instance is a class")
        .iter()
        .map(|f| f.ty.clone())
        .collect()
}

fn owned(class: TypeId) -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(class)))
}

/// The classes the body of `function` allocates, and the classes its method
/// and constructor calls target.
#[derive(Default)]
struct Named {
    allocated: Vec<TypeId>,
    called: Vec<TypeId>,
}

fn named_by(program: &HirProgram, function: &str) -> Named {
    struct Scan(Named);
    impl HirVisit for Scan {
        fn visit_expr(&mut self, e: &HirExpr) {
            match &e.kind {
                HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) => {
                    self.0.allocated.push(a.ty);
                }
                HirExprKind::Call(c) => {
                    if let HirCallTarget::Method { class, .. } | HirCallTarget::Constructor(class) =
                        &c.target
                    {
                        self.0.called.push(*class);
                    }
                }
                _ => {}
            }
            walk_hir_expr(self, e);
        }
    }
    let mut scan = Scan(Named::default());
    walk_hir_block(&mut scan, &user_fn(program, function).body);
    scan.0
}

/// Every class an emitted body names that has no layout of its own: an abstract
/// instance, or a generic template. An instantiated program holds none, because
/// codegen would reach a function nobody defines.
fn classes_without_layout_in_emitted_bodies(program: &HirProgram) -> Vec<String> {
    struct Scan<'a> {
        program: &'a HirProgram,
        function: &'a str,
        found: Vec<String>,
    }
    impl Scan<'_> {
        fn note(&mut self, class: TypeId) {
            if self.program.is_open_generic(class) {
                let name = self.program.type_def(class).name().to_string();
                self.found.push(format!("{} names `{name}`", self.function));
            }
        }
    }
    impl HirVisit for Scan<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            let mut classes = HashSet::new();
            e.ty.collect_class_ids(&mut classes);
            match &e.kind {
                HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) => {
                    classes.insert(a.ty);
                }
                HirExprKind::Call(c) => {
                    if let HirCallTarget::Method { class, .. } | HirCallTarget::Constructor(class) =
                        &c.target
                    {
                        classes.insert(*class);
                    }
                }
                _ => {}
            }
            for class in classes {
                self.note(class);
            }
            walk_hir_expr(self, e);
        }
    }
    let mut found = Vec::new();
    for f in program
        .iter_user_functions()
        .filter(|f| !f.is_template_body)
    {
        let mut scan = Scan {
            program,
            function: &f.name,
            found: Vec::new(),
        };
        walk_hir_block(&mut scan, &f.body);
        found.extend(scan.found);
    }
    found
}

fn assert_emitted_bodies_are_concrete(program: &HirProgram) {
    let leaks = classes_without_layout_in_emitted_bodies(program);
    assert!(leaks.is_empty(), "{leaks:?}");
}

#[test]
fn test_instantiate_generic_class_naming_another_on_its_parameter_rebinds_the_field() {
    let program = analyze_code_uninlined(&with_wrapper(
        "\
class Box<T> {
    inner : Wrapper<T>;
    Box(value : T) {
        self.inner = new Wrapper<T>(value);
    }
    pub fn get(self) : T {
        return self.inner.get();
    }
}
fn main() : i32 {
    let b : Box<i32> = new Box<i32>(7);
    return b.get() - 7;
}
",
    ));
    let wrapper = id_of(&program, "Wrapper<i32>");
    assert_eq!(field_types(&program, "Box<i32>"), vec![owned(wrapper)]);
    assert_emitted_bodies_are_concrete(&program);
}

#[test]
fn test_instantiate_generic_class_allocation_of_the_inner_class_names_the_concrete_instance() {
    let program = analyze_code_uninlined(&with_wrapper(
        "\
class Box<T> {
    inner : Wrapper<T>;
    Box(value : T) {
        self.inner = new Wrapper<T>(value);
    }
}
fn main() : i32 {
    let b : Box<i32> = new Box<i32>(7);
    return 0;
}
",
    ));
    let wrapper = id_of(&program, "Wrapper<i32>");
    let named = named_by(&program, "Box<i32>::__ctor");
    assert_eq!(named.allocated, vec![wrapper]);
    assert_emitted_bodies_are_concrete(&program);
}

#[test]
fn test_instantiate_generic_class_call_through_the_inner_instance_targets_its_method() {
    let program = analyze_code_uninlined(&with_wrapper(
        "\
class Box<T> {
    inner : Wrapper<T>;
    Box(value : T) {
        self.inner = new Wrapper<T>(value);
    }
    pub fn get(self) : T {
        return self.inner.get();
    }
}
fn main() : i32 {
    let b : Box<i32> = new Box<i32>(7);
    return b.get();
}
",
    ));
    let wrapper = id_of(&program, "Wrapper<i32>");
    let named = named_by(&program, "Box<i32>.get");
    assert_eq!(named.called, vec![wrapper]);
}

#[test]
fn test_instantiate_generic_class_method_returning_the_inner_class_is_rebound() {
    let program = analyze_code_uninlined(&with_wrapper(
        "\
class Box<T> {
    inner : Wrapper<T>;
    Box(value : T) {
        self.inner = new Wrapper<T>(value);
    }
    pub fn cell(self) : Wrapper<T> {
        return self.inner;
    }
    pub fn first(self) : T {
        return self.cell().get();
    }
}
fn main() : i32 {
    let b : Box<i32> = new Box<i32>(7);
    return b.cell().get() - b.first();
}
",
    ));
    let wrapper = id_of(&program, "Wrapper<i32>");
    let cell = user_fn(&program, "Box<i32>.cell");
    assert_eq!(cell.return_type, owned(wrapper));
    assert_emitted_bodies_are_concrete(&program);
}

#[test]
fn test_instantiate_generic_class_two_parameters_bind_the_inner_class_to_its_own_argument() {
    let program = analyze_code_uninlined(&with_wrapper(
        "\
class Pair<K, V> {
    pub(file) key : K;
    cell : Wrapper<V>;
    Pair(key : K, value : V) {
        self.key = key;
        self.cell = new Wrapper<V>(value);
    }
    pub fn value(self) : V {
        return self.cell.get();
    }
}
fn main() : i32 {
    let p : Pair<i32, string> = new Pair<i32, string>(1, \"x\");
    return p.key - 1;
}
",
    ));
    let on_value = id_of(&program, "Wrapper<string>");
    assert_eq!(
        field_types(&program, "Pair<i32, string>"),
        vec![HirType::I32, owned(on_value)]
    );
    assert!(
        type_named(&program, "Wrapper<i32>").is_none(),
        "the inner class follows the second argument, not the first"
    );
    assert_emitted_bodies_are_concrete(&program);
}

#[test]
fn test_instantiate_generic_class_three_levels_resolve_to_one_instance_each() {
    let program = analyze_code_uninlined(
        "\
class Leaf<T> {
    value : T;
    Leaf(value : T) {
        self.value = value;
    }
    pub fn get(self) : T {
        return self.value;
    }
}
class Mid<T> {
    leaf : Leaf<T>;
    Mid(value : T) {
        self.leaf = new Leaf<T>(value);
    }
    pub fn get(self) : T {
        return self.leaf.get();
    }
}
class Outer<T> {
    mid : Mid<T>;
    Outer(value : T) {
        self.mid = new Mid<T>(value);
    }
    pub fn get(self) : T {
        return self.mid.get();
    }
}
fn main() : i32 {
    let o : Outer<i32> = new Outer<i32>(7);
    return o.get() - 7;
}
",
    );
    let mid = id_of(&program, "Mid<i32>");
    let leaf = id_of(&program, "Leaf<i32>");
    assert_eq!(field_types(&program, "Outer<i32>"), vec![owned(mid)]);
    assert_eq!(field_types(&program, "Mid<i32>"), vec![owned(leaf)]);
    assert_emitted_bodies_are_concrete(&program);
}

#[test]
fn test_instantiate_generic_class_each_argument_gets_its_own_inner_instance() {
    let program = analyze_code_uninlined(&with_wrapper(
        "\
class Box<T> {
    inner : Wrapper<T>;
    Box(value : T) {
        self.inner = new Wrapper<T>(value);
    }
    pub fn get(self) : T {
        return self.inner.get();
    }
}
fn main() : i32 {
    let a : Box<i32> = new Box<i32>(7);
    let b : Box<string> = new Box<string>(\"x\");
    return a.get() - 7;
}
",
    ));
    let on_int = id_of(&program, "Wrapper<i32>");
    let on_string = id_of(&program, "Wrapper<string>");
    assert_ne!(on_int, on_string);
    assert_eq!(field_types(&program, "Box<i32>"), vec![owned(on_int)]);
    assert_eq!(field_types(&program, "Box<string>"), vec![owned(on_string)]);
    assert_emitted_bodies_are_concrete(&program);
}

#[test]
fn test_instantiate_generic_class_second_user_of_an_abstract_instance_rebinds_its_dependencies() {
    let program = analyze_code_uninlined(&with_wrapper(
        "\
class Other<T> {
    w : Wrapper<T>;
    Other(value : T) {
        self.w = new Wrapper<T>(value);
    }
    pub fn cell(self) : Wrapper<T> {
        return self.w;
    }
}
class First<T> {
    o : Other<T>;
    First(value : T) {
        self.o = new Other<T>(value);
    }
    pub fn get(self) : T {
        return self.o.cell().get();
    }
}
class Second<T> {
    o : Other<T>;
    Second(value : T) {
        self.o = new Other<T>(value);
    }
    pub fn get(self) : T {
        return self.o.cell().get();
    }
}
fn main() : i32 {
    let a : First<i32> = new First<i32>(7);
    let b : Second<i32> = new Second<i32>(7);
    return a.get() - b.get();
}
",
    ));
    let wrapper = id_of(&program, "Wrapper<i32>");
    for user in ["First<i32>.get", "Second<i32>.get"] {
        assert!(
            named_by(&program, user).called.contains(&wrapper),
            "{user} must reach the concrete `Wrapper<i32>` through `Other<i32>`"
        );
    }
    assert_emitted_bodies_are_concrete(&program);
}

#[test]
fn test_instantiate_generic_class_reuses_the_instance_the_program_names_directly() {
    let program = analyze_code_uninlined(&with_wrapper(
        "\
class Box<T> {
    inner : Wrapper<T>;
    Box(value : T) {
        self.inner = new Wrapper<T>(value);
    }
}
fn main() : i32 {
    let w : Wrapper<i32> = new Wrapper<i32>(1);
    let b : Box<i32> = new Box<i32>(7);
    return w.get() - 1;
}
",
    ));
    let direct = id_of(&program, "Wrapper<i32>");
    assert_eq!(field_types(&program, "Box<i32>"), vec![owned(direct)]);
    let instances = program
        .types
        .iter()
        .filter(|(_, def)| def.name() == "Wrapper<i32>")
        .count();
    assert_eq!(instances, 1, "one cache entry per argument list");
}

#[test]
fn test_instantiate_generic_class_never_instantiated_leaves_only_template_bodies() {
    let program = analyze_code_uninlined(&with_wrapper(
        "\
class Box<T> {
    inner : Wrapper<T>;
    Box(value : T) {
        self.inner = new Wrapper<T>(value);
    }
    pub fn get(self) : T {
        return self.inner.get();
    }
}
fn main() : i32 {
    return 0;
}
",
    ));
    let (open, _) = type_named(&program, "Wrapper<T0>").expect("the abstract instance exists");
    assert!(program.class_is_abstract_instance(open));
    let bodies: Vec<_> = program
        .functions
        .iter()
        .filter(|f| f.kind.class() == Some(open))
        .collect();
    assert!(!bodies.is_empty());
    assert!(bodies.iter().all(|f| f.is_template_body));
    assert!(type_named(&program, "Wrapper<i32>").is_none());
}

#[test]
fn test_instantiate_generic_class_applied_from_the_outside_keeps_working() {
    let program = analyze_code_uninlined(&with_wrapper(
        "\
class Box<T> {
    value : T;
    Box(own value : T) {
        self.value = value;
    }
    pub fn get(self) : T {
        return self.value;
    }
}
fn main() : i32 {
    let b : Box<Wrapper<i32>> = new Box<Wrapper<i32>>(new Wrapper<i32>(7));
    return b.get().get() - 7;
}
",
    ));
    assert!(type_named(&program, "Wrapper<i32>").is_some());
    assert_emitted_bodies_are_concrete(&program);
}

#[test]
fn test_instantiate_generic_stdlib_class_naming_another_on_its_parameter_rebinds_it() {
    let program = analyze_code_uninlined(
        "\
use std::core::util::OptionalCell;
fn main() : i32 {
    let s : OptionalCell<i32> = new OptionalCell<i32>(true, 7);
    return s.orElse(0) - 7;
}
",
    );
    let optional = id_of(&program, "Optional<i32>");
    assert_eq!(
        field_types(&program, "OptionalCell<i32>"),
        vec![owned(optional)]
    );
    assert_emitted_bodies_are_concrete(&program);
}

#[test]
fn test_instantiate_generic_class_function_call_on_an_inner_instance_is_refused() {
    let (_, errors) = analyze_code_recovering(&with_wrapper(
        "\
fn show<U>(x : U) : i32 {
    return 1;
}
class Box<T> {
    inner : Wrapper<T>;
    Box(value : T) {
        self.inner = new Wrapper<T>(value);
    }
    pub fn probe(self) : i32 {
        return show(self.inner);
    }
}
",
    ));
    assert!(
        errors.iter().any(|e| e
            .message
            .contains("`show` cannot take a value whose type depends on the type parameter")),
        "{errors:?}"
    );
}

/// `T` inside a generic function is that function's parameter, so the class it
/// applies to `T` is rebound by each copy of the function.
#[test]
fn test_instantiate_generic_function_naming_a_class_on_its_parameter_rebinds_it() {
    let program = analyze_code_uninlined(&with_wrapper(
        "\
fn through<T>(value : T) : T {
    let w : Wrapper<T> = new Wrapper<T>(value);
    return w.get();
}
fn main() : i32 {
    let b : bool = through(true);
    return through(7) - 7;
}
",
    ));
    assert!(type_named(&program, "Wrapper<i32>").is_some());
    assert!(type_named(&program, "Wrapper<bool>").is_some());
    assert_emitted_bodies_are_concrete(&program);
}

/// The copy of `through` cut inside `relay<U>` still names an open instance; the
/// copy cut from that one must rebind it again.
#[test]
fn test_instantiate_generic_function_called_from_generic_code_rebinds_at_each_step() {
    let program = analyze_code_uninlined(&with_wrapper(
        "\
fn through<T>(value : T) : T {
    let w : Wrapper<T> = new Wrapper<T>(value);
    return w.get();
}
fn relay<U>(value : U) : U {
    return through(value);
}
class Relay<V> {
    Relay() {}
    pub fn send(self, value : V) : V {
        return relay(value);
    }
}
fn main() : i32 {
    let r = new Relay<i32>();
    return r.send(7) - 7;
}
",
    ));
    assert!(type_named(&program, "Wrapper<i32>").is_some());
    assert_emitted_bodies_are_concrete(&program);
}

/// No value has the type of a template, so a call through the trait it implements
/// cannot reach its methods.
#[test]
fn test_trait_dispatch_rows_of_a_generic_class_name_its_instances_only() {
    let program = analyze_code_uninlined(
        "\
trait Resource { fn get(self) : i32; }
class Held<T> : Resource {
    value : T;
    Held(value : T) { self.value = value; }
    pub fn get(self) : i32 { return 1; }
}
fn read(resource : Resource) : i32 { return resource.get(); }
fn main() : i32 { return read(new Held<i32>(7)) - 1; }
",
    );
    let instance = id_of(&program, "Held<i32>");
    let resource = id_of(&program, "Resource");
    let declarers: Vec<TypeId> = program
        .trait_dispatch_rows
        .keys()
        .filter(|(declared, _)| *declared == resource)
        .map(|(_, class)| *class)
        .collect();
    assert_eq!(declarers, vec![instance]);
}
