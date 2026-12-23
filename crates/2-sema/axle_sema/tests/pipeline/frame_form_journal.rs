//! Why a function that waits keeps a stack of its own, in the words the
//! decision journal gives.

use axle_sema_decisions::{recorder, Subject};

use super::analyze_code;

const PROGRAM: &str = r#"
class Napping { pub(file) n : i32; constructor() { sleep(1); self.n = 1; } }
class Dozing { pub(file) n : i32; constructor() { self.n = 1; } drop() { sleep(1); } }
trait Rests { fn rest(self) : i32; }
class Rester : Rests {
    pub(file) n : i32;
    constructor() { self.n = 1; }
    fn rest(self) : i32 { sleep(1); return self.n; }
}
fn sleeps() : i32 { sleep(1); return 1; }
fn waits_under_a_monitor(r : Rester) : i32 {
    var n : i32 = 0;
    synchronized (r) { n = sleeps(); }
    return n;
}
fn waits_in_a_constructor() : i32 { let n : Napping = new Napping(); return n.n; }
fn waits_in_a_destructor() : i32 { let d : Dozing = new Dozing(); return d.n; }
fn waits_through_a_trait(r : Rests) : i32 { return r.rest(); }
fn main() : i32 {
    let r : Rester = new Rester();
    return waits_under_a_monitor(r) + waits_in_a_constructor() + waits_in_a_destructor()
        + waits_through_a_trait(r);
}
"#;

/// Each waiting function of [`PROGRAM`], and the reason it keeps a stack.
///
/// Entering a monitor parks, so it is the reason found first for a wait under
/// one. A trait call goes through the function that dispatches it, which is
/// where the slot is.
const REASONS: [(&str, &str); 4] = [
    (
        "waits_under_a_monitor",
        "it enters `synchronized`, whose monitor has no suspend form",
    ),
    ("waits_in_a_constructor", "it waits through a constructor"),
    (
        "waits_in_a_destructor",
        "it waits through a destructor or a release",
    ),
    ("__trait_call$Rests$rest", "it waits through a trait slot"),
];

#[test]
fn test_frame_form_journal_names_why_each_function_keeps_a_stack() {
    let recording = recorder().expect("a fresh thread is not recording");
    analyze_code(PROGRAM).expect("the fixture compiles");
    let forms: Vec<String> = recording
        .take()
        .into_iter()
        .filter(|decision| decision.subject == Subject::FrameForm)
        .map(|decision| decision.detail)
        .collect();
    for (function, reason) in REASONS {
        let expected = format!("`{function}` keeps a stack of its own: {reason}");
        assert!(
            forms.iter().any(|form| form.starts_with(&expected)),
            "expected {expected:?} among {forms:#?}"
        );
    }
}
