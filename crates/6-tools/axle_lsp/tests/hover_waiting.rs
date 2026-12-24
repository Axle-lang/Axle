//! Hover says whether a function waits, because of what, and whether the task a
//! `spawn` starts keeps a stack.

mod common;

use common::hover_on;

const SOURCE: &str = "\
fn nap() : i32 {
    sleep(1);
    return 1;
}
fn through() : i32 { return nap() + 1; }
fn awaits() : i32 { let f = spawn nap(); return await f; }
fn pure(n : i32) : i32 { return n * 2; }
fn guarded() : i32 {
    var r = 0;
    try { r = nap(); } finally { r = r + 1; }
    return r;
}
fn applies(callback : () => i32) : i32 { return callback(); }
class Door {
    pub(file) n : i32;
    constructor() { self.n = 0; }
    pub(file) fn enter(self) : i32 { synchronized (self) { return self.n; } }
}
trait Rests { fn rest(self) : i32; }
class Cat : Rests {
    pub(file) n : i32;
    constructor() { self.n = 1; }
    pub fn rest(self) : i32 { sleep(1); return self.n; }
}
fn lets_rest(r : Rests) : i32 { return r.rest(); }
fn main() : i32 {
    let light = spawn through();
    let heavy = spawn guarded();
    let quick = spawn pure(1);
    let timer = spawn sleep(5);
    await timer;
    return await light + await heavy + await quick + awaits();
}
";

#[test]
fn test_hover_function_name_says_what_it_waits_on_and_where() {
    let nap = hover_on(SOURCE, "fn nap");
    assert!(nap.contains("fn nap() : i32"), "{nap}");
    assert!(nap.contains("**Waits** · calls `sleep` (line 2)"), "{nap}");
    let through = hover_on(SOURCE, "fn through");
    assert!(through.contains("calls `nap` (line 5)"), "{through}");
    let awaits = hover_on(SOURCE, "fn awaits");
    assert!(awaits.contains("awaits a task"), "{awaits}");
}

#[test]
fn test_hover_method_name_says_it_enters_a_lock() {
    let text = hover_on(SOURCE, "fn enter");
    assert!(text.contains("enters a `synchronized` block"), "{text}");
}

#[test]
fn test_hover_function_calling_through_a_trait_names_the_trait_method() {
    let text = hover_on(SOURCE, "fn lets_rest");
    assert!(
        text.contains("calls `Rests.rest`, which waits in one of its types (line 25)"),
        "{text}"
    );
}

#[test]
fn test_hover_call_says_the_callee_waits() {
    let text = hover_on(SOURCE, "return nap");
    assert!(text.contains("**Waits**"), "{text}");
}

#[test]
fn test_hover_function_value_may_wait() {
    let text = hover_on(SOURCE, "fn applies");
    assert!(text.contains("**May wait**"), "{text}");
}

#[test]
fn test_hover_function_that_does_not_wait_says_nothing_of_it() {
    let text = hover_on(SOURCE, "fn pure");
    assert!(text.contains("fn pure(n: i32) : i32"), "{text}");
    assert!(!text.to_lowercase().contains("wait"), "{text}");
}

#[test]
fn test_hover_spawn_says_whether_the_task_keeps_a_stack() {
    let light = hover_on(SOURCE, "light = spawn");
    assert!(light.contains("**No stack while it waits**"), "{light}");
    let heavy = hover_on(SOURCE, "heavy = spawn");
    assert!(heavy.contains("**Keeps a stack**"), "{heavy}");
    assert!(heavy.contains("a `try` that has a `finally`"), "{heavy}");
    let quick = hover_on(SOURCE, "quick = spawn");
    assert!(quick.contains("never waits"), "{quick}");
    let timer = hover_on(SOURCE, "timer = spawn");
    assert!(timer.contains("**No stack**"), "{timer}");
}
