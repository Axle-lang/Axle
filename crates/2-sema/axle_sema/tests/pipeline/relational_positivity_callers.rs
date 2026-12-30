//! The `cap >= 1` floor of a container rests on **every** caller of the method that
//! rebinds the capacity, wherever that caller stands.
//!
//! The proof reads the bodies that call the method and no other. One it does not
//! find is one it does not refuse: a hidden `regrow(0)` would leave the floor
//! published, and a masked access without its bounds check. Each program below
//! hides that call in another place, and the floor must be gone.

use axle_hir_core::positions::FieldIndex;

use axle_hir::program::{HirFieldTerm, HirTypeDef};

use super::analyze_code;

const RING: &str = r#"
class Ring {
    buf  : i64[];
    cap  : i64;
    mask : i64;
    Ring() {
        self.cap = 16;
        self.mask = 15;
        self.buf = new i64[16];
    }
    pub fn regrow(mut self, newCap : i64) : void {
        self.cap = newCap;
        self.mask = newCap - 1;
        self.buf = new i64[newCap];
    }
}
"#;

/// `cap`, by its position among the fields of `Ring`.
const CAP: HirFieldTerm = HirFieldTerm::Field(FieldIndex::new(1));

/// Whether `Ring` publishes `cap >= 1` in a program made of it, `declarations`, and
/// a `main` running `body` after a sound `regrow(64)`.
fn publishes_the_floor(declarations: &str, body: &str) -> bool {
    let source = format!(
        "{RING}{declarations}
fn main() : i32 {{
    let r : Ring = new Ring();
    r.regrow(64);
    {body}
    return 0;
}}"
    );
    let program = analyze_code(&source).expect("fixture must analyse");
    let ring = program
        .types
        .iter()
        .find(|(_, def)| matches!(def, HirTypeDef::Class { name, .. } if name == "Ring"))
        .map(|(id, _)| *id)
        .expect("the fixture declares `Ring`");
    program
        .class_invariants
        .get(&ring)
        .into_iter()
        .flatten()
        .any(|edge| edge.hi == HirFieldTerm::Zero && edge.lo == CAP && edge.bound <= -1)
}

/// The control: without it, the tests below would hold on a proof that never
/// succeeds.
#[test]
fn test_positivity_callers_all_sound_publish_the_floor() {
    assert!(publishes_the_floor("", ""));
}

#[test]
fn test_positivity_callers_a_second_call_of_the_same_body_is_read() {
    assert!(!publishes_the_floor("", "r.regrow(0);"));
}

#[test]
fn test_positivity_callers_a_free_function_is_read() {
    let shrink = "fn shrink(mut r : Ring) : void { r.regrow(0); }";
    assert!(!publishes_the_floor(shrink, "shrink(mut r);"));
}

#[test]
fn test_positivity_callers_a_method_of_another_class_is_read() {
    let owner = r#"
class Owner {
    ring : Ring;
    Owner() { self.ring = new Ring(); }
    pub fn reset(mut self) : void { self.ring.regrow(0); }
}
"#;
    assert!(!publishes_the_floor(
        owner,
        "let o : Owner = new Owner(); o.reset();"
    ));
}

#[test]
fn test_positivity_callers_a_lambda_is_read() {
    let lambda = r#"
    let shrink : (i64) => i64 = (n : i64) => {
        let q : Ring = new Ring();
        q.regrow(n);
        return n;
    };
    shrink(0);
"#;
    assert!(!publishes_the_floor("", lambda));
}

#[test]
fn test_positivity_callers_a_deferred_call_is_read() {
    assert!(!publishes_the_floor("", "defer r.regrow(0);"));
}
