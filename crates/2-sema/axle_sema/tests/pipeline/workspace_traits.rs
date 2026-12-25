//! Trait default bodies across the crate boundary.
//!
//! A trait's default body lives on its declaration, and a dependency's
//! declaration is gone once its crate has been lowered. These tests read what
//! the dependent crate's declarers end up with — a graft, a dispatch row —
//! for each kind of declarer and each way the trait is reached, and what a
//! default the dependent crate cannot carry is reported as.

use axle_hir_core::ids::{CrateId, FunctionId, TypeId};

use axle_hir::expr::HirExprKind;
use axle_hir::program::{HirFunction, HirTypeDef};
use axle_hir::stmt::HirStmtKind;

use axle_lexer::tokenize;
use axle_parser::parse;

use axle_sema::{
    analyze_workspace, AnalyzeOptions, CrateInput, EntryPoint, ErrorCode, HirProgram, SemanticError,
};

/// The dependency's crate id and the application's.
const LIBRARY: u32 = 0;
const APPLICATION: u32 = 1;

/// The value the library's default `flex` returns.
const DEFAULT_FLEX: i128 = 5;

fn crate_input(id: u32, name: &str, deps: &[(&str, u32)], src: &str) -> CrateInput {
    let tokens = tokenize(src).expect("lex");
    let program = parse(tokens).expect("parse");
    CrateInput {
        id: CrateId::new(id),
        name: name.to_string(),
        deps: deps
            .iter()
            .map(|(alias, crate_id)| (alias.to_string(), CrateId::new(*crate_id)))
            .collect(),
        is_root: !deps.is_empty(),
        program,
    }
}

/// Analyse a library and the application that depends on it.
fn analyze(library: &str, application: &str) -> Result<HirProgram, Vec<SemanticError>> {
    let crates = vec![
        crate_input(LIBRARY, "dep", &[], library),
        crate_input(APPLICATION, "app", &[("dep", LIBRARY)], application),
    ];
    analyze_workspace(
        &crates,
        AnalyzeOptions::with_stdlib(super::stdlib_metadata())
            .with_entry_point(EntryPoint::Optional),
    )
}

/// Analyse a pair that must compile, or fail naming the diagnostics.
fn analyze_clean(library: &str, application: &str) -> HirProgram {
    match analyze(library, application) {
        Ok(hir) => hir,
        Err(errors) => panic!("the workspace must analyse: {errors:?}"),
    }
}

/// Analyse a pair that must be refused, returning the diagnostics.
fn analyze_refused(library: &str, application: &str) -> Vec<SemanticError> {
    match analyze(library, application) {
        Ok(_) => panic!("the workspace must be refused"),
        Err(errors) => errors,
    }
}

fn type_named(hir: &HirProgram, wanted: &str) -> TypeId {
    hir.types
        .iter()
        .find_map(|(id, def)| match def {
            HirTypeDef::Class { name, .. }
            | HirTypeDef::Struct { name, .. }
            | HirTypeDef::Enum { name, .. }
            | HirTypeDef::Trait { name, .. }
                if name == wanted =>
            {
                Some(*id)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no type named `{wanted}` in the merged program"))
}

/// The integer a function returns, whether the lowerer left the `return` among
/// the statements or parked it as the block's result.
fn returned_int(f: &HirFunction) -> Option<i128> {
    let literal = |kind: &HirExprKind| match kind {
        HirExprKind::IntLiteral(v) => Some(*v),
        _ => None,
    };
    f.body
        .stmts
        .iter()
        .find_map(|s| match &s.kind {
            HirStmtKind::Return(Some(e)) => literal(&e.kind),
            _ => None,
        })
        .or_else(|| f.body.result.as_deref().and_then(|e| literal(&e.kind)))
}

fn row(hir: &HirProgram, trait_id: TypeId, declarer: TypeId) -> Vec<FunctionId> {
    hir.trait_dispatch_rows
        .get(&(trait_id, declarer))
        .cloned()
        .unwrap_or_else(|| panic!("no dispatch row for the pair"))
}

const WIDGET_LIBRARY: &str = "\
pub trait Widget {
    fn measure(self) : i32;
    fn flex(self) : i32 { return 5; }
}
pub class Box : Widget {
    pub fn measure(self) : i32 { return 1; }
}
pub fn total(w : Widget) : i32 { return w.measure() + w.flex(); }
";

/// The reproduction: a class of the dependent crate omits the dependency
/// trait's defaulted method, and its dispatch row carries the default.
///
/// Without the graft the pair `(Widget, Mine)` has no row at all, so the
/// lookup below fails — and, with the conformance refusal in place, the
/// analysis itself fails before it.
#[test]
fn test_dependent_class_row_carries_the_dependency_trait_default() {
    let hir = analyze_clean(
        WIDGET_LIBRARY,
        "use dep::{Widget, total};
class Mine : Widget { pub fn measure(self) : i32 { return 7; } }
fn run() : i32 { let m = new Mine(); return total(m); }
",
    );
    let (widget, mine) = (type_named(&hir, "Widget"), type_named(&hir, "Mine"));
    let slots = row(&hir, widget, mine);
    assert_eq!(slots.len(), 2, "one slot per contract method: {slots:?}");
    let flex = hir
        .trait_default_impl_for(mine, "flex")
        .expect("the omitted `flex` is grafted onto Mine");
    assert_eq!(slots[1], flex, "the row's `flex` slot is the graft");
    assert_eq!(
        returned_int(hir.function(flex)),
        Some(DEFAULT_FLEX),
        "the graft carries the library's default body"
    );
    assert_eq!(
        hir.function(flex).crate_id,
        CrateId::new(APPLICATION),
        "the body is lowered in the implementing crate"
    );
}

/// A class that writes the method itself keeps its own body: no graft, and the
/// row names the class's method.
#[test]
fn test_dependent_class_override_wins_over_the_dependency_default() {
    let hir = analyze_clean(
        WIDGET_LIBRARY,
        "use dep::Widget;
class Mine : Widget {
    pub fn measure(self) : i32 { return 7; }
    pub fn flex(self) : i32 { return 9; }
}
",
    );
    let (widget, mine) = (type_named(&hir, "Widget"), type_named(&hir, "Mine"));
    assert!(hir.trait_default_impl_for(mine, "flex").is_none());
    let own = hir
        .resolve_class_method_fid(mine, "flex")
        .expect("Mine declares flex");
    assert_eq!(row(&hir, widget, mine)[1], own);
}

/// Two declarers in the dependent crate each get their own graft and row.
#[test]
fn test_two_dependent_classes_each_get_a_graft_and_a_row() {
    let hir = analyze_clean(
        WIDGET_LIBRARY,
        "use dep::Widget;
class First : Widget { pub fn measure(self) : i32 { return 2; } }
class Second : Widget { pub fn measure(self) : i32 { return 3; } }
",
    );
    let widget = type_named(&hir, "Widget");
    let grafts: Vec<FunctionId> = ["First", "Second"]
        .iter()
        .map(|name| {
            let class = type_named(&hir, name);
            let graft = hir
                .trait_default_impl_for(class, "flex")
                .expect("each class is grafted");
            assert_eq!(row(&hir, widget, class)[1], graft);
            graft
        })
        .collect();
    assert_ne!(grafts[0], grafts[1], "a graft is per declarer");
}

/// A subclass of a dependent class reaches the base's graft through its chain.
#[test]
fn test_dependent_subclass_row_reaches_the_base_class_graft() {
    let hir = analyze_clean(
        WIDGET_LIBRARY,
        "use dep::Widget;
class Base : Widget { pub fn measure(self) : i32 { return 2; } }
class Derived extends Base { }
",
    );
    let widget = type_named(&hir, "Widget");
    let (base, derived) = (type_named(&hir, "Base"), type_named(&hir, "Derived"));
    let graft = hir
        .trait_default_impl_for(base, "flex")
        .expect("Base is grafted");
    assert_eq!(row(&hir, widget, derived)[1], graft);
}

/// A dependency trait that extends another dependency trait: the dependent
/// crate imports only the sub-trait and still receives the base trait's default.
#[test]
fn test_dependent_class_inherits_a_default_through_a_dependency_supertrait() {
    let hir = analyze_clean(
        "pub trait Base {
    fn id(self) : i32;
    fn flex(self) : i32 { return 5; }
}
pub trait Widget : Base {
    fn measure(self) : i32;
}
",
        "use dep::Widget;
class Mine : Widget {
    pub fn id(self) : i32 { return 1; }
    pub fn measure(self) : i32 { return 7; }
}
",
    );
    let (base, mine) = (type_named(&hir, "Base"), type_named(&hir, "Mine"));
    let flex = hir
        .trait_default_impl_for(mine, "flex")
        .expect("the supertrait's default is grafted");
    assert_eq!(row(&hir, base, mine)[1], flex);
}

/// A struct of the dependent crate takes the dependency's default too: the
/// mechanism is the trait's, not the declarer kind's.
#[test]
fn test_dependent_struct_inherits_a_default_of_a_dependency_trait() {
    let hir = analyze_clean(
        WIDGET_LIBRARY,
        "use dep::Widget;
struct Bot : Widget {
    v : i32;
    fn measure(self) : i32 { return self.v; }
}
",
    );
    let bot = type_named(&hir, "Bot");
    let flex = hir
        .trait_default_impl_for(bot, "flex")
        .expect("the omitted `flex` is grafted onto Bot");
    assert_eq!(returned_int(hir.function(flex)), Some(DEFAULT_FLEX));
}

/// An enum of the dependent crate takes it by value.
#[test]
fn test_dependent_enum_inherits_a_default_of_a_dependency_trait() {
    let hir = analyze_clean(
        WIDGET_LIBRARY,
        "use dep::Widget;
enum Mode : Widget {
    Fast,
    Slow,
    fn measure(self) : i32 { return 3; }
}
",
    );
    let mode = type_named(&hir, "Mode");
    assert!(
        hir.trait_default_impl_for(mode, "flex").is_some(),
        "the omitted `flex` is grafted onto Mode"
    );
}

/// A default whose body calls a free function of the trait's crate cannot be
/// read in the declarer's namespace: it is refused at the declarer, and
/// no second diagnostic about a missing row follows.
#[test]
fn test_dependency_default_naming_a_free_function_is_refused_not_dropped() {
    let errors = analyze_refused(
        "pub trait Widget {
    fn measure(self) : i32;
    fn flex(self) : i32 { return helper(); }
}
pub fn helper() : i32 { return 3; }
",
        "use dep::Widget;
class Mine : Widget { pub fn measure(self) : i32 { return 7; } }
",
    );
    let refused: Vec<&SemanticError> = errors
        .iter()
        .filter(|e| e.code == ErrorCode::E0026)
        .collect();
    assert_eq!(refused.len(), 1, "{errors:?}");
    assert!(
        refused[0].message.contains("Mine")
            && refused[0].message.contains("Widget")
            && refused[0].message.contains("flex")
            && refused[0].message.contains("free function"),
        "the diagnostic names the class, trait, method and reason: {}",
        refused[0].message
    );
}

/// A generic dependency trait binds its parameters per declarer; its resolved
/// contract cannot stand in for the body's signature, so the default is refused.
#[test]
fn test_generic_dependency_trait_default_is_refused_with_its_reason() {
    let errors = analyze_refused(
        "pub trait Source<T> {
    fn next(self) : T;
    fn size(self) : i32 { return 1; }
}
",
        "use dep::Source;
class Counter : Source<i32> { pub fn next(self) : i32 { return 1; } }
",
    );
    assert!(
        errors
            .iter()
            .any(|e| e.code == ErrorCode::E0026
                && e.message.contains("the trait has type parameters")),
        "{errors:?}"
    );
}

/// The same omission with the trait reached under a local alias: the graft is
/// keyed by the trait's id, not by the name a crate writes.
#[test]
fn test_aliased_dependency_trait_default_is_grafted() {
    let hir = analyze_clean(
        WIDGET_LIBRARY,
        "use dep::Widget as Part;
class Mine : Part { pub fn measure(self) : i32 { return 7; } }
",
    );
    let mine = type_named(&hir, "Mine");
    assert!(hir.trait_default_impl_for(mine, "flex").is_some());
}
