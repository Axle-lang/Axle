//! Every allocation site of an analysed program names the constructor it runs.
//!
//! A `new C(args)` the source wrote is resolved where it is lowered. A site the
//! compiler builds — the box of a value handed to a trait parameter — has no
//! argument list to resolve against, and a reader that found it unanswered
//! would have to walk the hierarchy itself. These tests hold the answer on the
//! node, read off a program the real front end produced.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::HirExpr;
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::analyze_code;

/// One allocation site: the class it builds and the constructor stamped on it.
struct Site {
    class: TypeId,
    ctor: Option<FunctionId>,
}

#[derive(Default)]
struct Sites {
    found: Vec<Site>,
}

impl HirVisit for Sites {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(class) = expr.allocation_ctor_type() {
            self.found.push(Site {
                class,
                ctor: expr.allocation_ctor_fid(),
            });
        }
        walk_hir_expr(self, expr);
    }
}

fn allocation_sites(program: &HirProgram) -> Vec<Site> {
    let mut sites = Sites::default();
    sites.visit_program(program);
    sites.found
}

/// Whether `class` or one of its ancestors declares a constructor.
fn chain_declares_a_constructor(program: &HirProgram, class: TypeId) -> bool {
    program.base_chain(class).any(|level| {
        program.functions.iter().any(
            |f| matches!(&f.kind, HirFunctionKind::Constructor { class, .. } if *class == level),
        )
    })
}

const VALUE_HANDED_TO_A_TRAIT: &str = "trait Doubler {
     fn double(self) : i32;
 }
 impl Doubler for i32 {
     fn double(self) : i32 { return self * 2; }
 }
 fn twice(d : Doubler) : i32 { return d.double(); }
 fn main() : i32 {
     let x : i32 = 21;
     return twice(x);
 }
";

/// The box of a value handed to a trait parameter is built by the compiler,
/// with the value as its one argument. Its constructor stores that value: a
/// site left unanswered is an object whose field is never written.
#[test]
fn test_site_constructor_compiler_built_box_names_its_constructor() {
    let program = analyze_code(VALUE_HANDED_TO_A_TRAIT).expect("the fixture compiles");

    let boxes: Vec<Site> = allocation_sites(&program)
        .into_iter()
        .filter(|site| chain_declares_a_constructor(&program, site.class))
        .collect();
    assert!(
        !boxes.is_empty(),
        "the fixture boxes a value: an allocation of a class with a constructor is expected"
    );
    assert!(
        boxes.iter().all(|site| site.ctor.is_some()),
        "every allocation of a class with a constructor names the one it runs"
    );
}

/// A subclass that declares no constructor runs its ancestor's, and the site
/// says so rather than leaving the walk to its reader.
#[test]
fn test_site_constructor_subclass_site_names_the_inherited_constructor() {
    let program = analyze_code(
        "class Base {
             n : i64;
             constructor(n : i64) { self.n = n; }
         }
         class Leaf extends Base { }
         fn main() : i32 {
             let leaf : Leaf = new Leaf(1);
             return 0;
         }
",
    )
    .expect("the fixture compiles");

    let base_ctor = program
        .functions
        .iter()
        .find(|f| {
            f.name.starts_with("Base") && matches!(f.kind, HirFunctionKind::Constructor { .. })
        })
        .map(|f| f.id)
        .expect("the fixture declares Base's constructor");
    let sites = allocation_sites(&program);
    assert!(
        sites.iter().any(|site| site.ctor == Some(base_ctor)),
        "the `new Leaf(1)` site names Base's constructor"
    );
}
