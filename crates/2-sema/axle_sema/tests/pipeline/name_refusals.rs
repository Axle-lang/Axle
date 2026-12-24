//! What a refusal says about a name, a call or a member that does not fit: the
//! near name, the members the type has, the form the author meant.
//!
//! The `compile_fail` samples hold only the error code. These hold the help,
//! which is what a reader without the source of the compiler acts on.

use super::analyze_code;

const ACCOUNT: &str = "class Account {
    balance : i64;
    Account(balance : i64) { self.balance = balance; }
    pub fn deposit(mut self, amount : i64) : void { self.balance += amount; }
    pub fn total(self) : i64 { return self.balance; }
    fn audit(self) : i64 { return self.balance; }
    pub static fn open(first : i64) : Account { return new Account(first); }
}
";

/// The one error `body` earns as the body of `main`, as `message` and `hint`.
fn refusal(body: &str) -> (String, String) {
    let source = format!("{ACCOUNT}fn main() : i32 {{ {body} return 0; }}");
    let errors = analyze_code(&source).expect_err("the fixture must be refused");
    let [error] = errors.as_slice() else {
        panic!("one mistake earns one error, got {errors:?}");
    };
    (
        error.message.clone(),
        error.hint.clone().unwrap_or_default(),
    )
}

#[test]
fn test_misspelt_names_are_answered_with_the_near_one() {
    let cases = [
        ("let total = 1; let b = totl;", "Did you mean `total`?"),
        (
            "let a : Acount = Account::open(1);",
            "Did you mean `Account`?",
        ),
        ("let a = Acount::open(1);", "Did you mean `Account`?"),
        ("let a = Account::opn(1);", "Did you mean `open`?"),
        (
            "let a = Account::open(1); a.totla();",
            "Did you mean `total`?",
        ),
        ("man();", "Did you mean `main`?"),
    ];
    for (body, expected) in cases {
        let (message, hint) = refusal(body);
        assert_eq!(hint, expected, "{body}: {message}");
    }
}

/// A member the caller may not reach is not offered to it.
#[test]
fn test_unknown_method_lists_only_what_can_be_called_from_here() {
    let (message, hint) = refusal("let a = Account::open(1); a.zzzzzz();");
    assert_eq!(message, "`Account` has no method `zzzzzz`");
    assert!(hint.contains("`deposit`, "), "{hint}");
    assert!(!hint.contains("audit"), "{hint}");
}

#[test]
fn test_member_used_in_the_other_form_says_which_it_is() {
    let (_, called) = refusal("let s = \"abc\"; s.length();");
    assert!(called.contains("Remove the parentheses"), "{called}");
    let (_, read) = refusal("let a = Account::open(1); let n = a.total;");
    assert!(read.contains("Call it"), "{read}");
}

/// The receiver is not an argument the author wrote, so it is not counted.
#[test]
fn test_argument_count_leaves_the_receiver_out() {
    let cases = [
        (
            "Account::open(1).deposit();",
            "takes 1 argument, but this call passes 0",
        ),
        (
            "Account::open(1).total(2);",
            "takes no argument, but this call passes 1",
        ),
        (
            "Account::open();",
            "`Account::open` takes 1 argument, but this call passes 0",
        ),
        (
            "let a = new Account();",
            "takes 1 argument, but this call passes 0",
        ),
        (
            "let a = new Account(1, 2, 3);",
            "takes 1 argument, but this call passes 3",
        ),
    ];
    for (body, expected) in cases {
        let (message, _) = refusal(body);
        assert!(message.contains(expected), "{body}: {message}");
    }
}

#[test]
fn test_argument_count_shows_the_declaration() {
    let (_, hint) = refusal("Account::open(1).deposit();");
    assert!(hint.contains("amount : i64"), "{hint}");
}

#[test]
fn test_private_member_says_whose_it_is_and_how_to_open_it() {
    let (message, hint) = refusal("Account::open(1).audit();");
    assert_eq!(message, "`audit` is private to `Account`");
    assert!(hint.contains("`pub fn audit(…)`"), "{hint}");
}

#[test]
fn test_class_or_value_called_like_a_function_says_what_it_is() {
    let (_, class) = refusal("let a = Account(1);");
    assert_eq!(class, "Write `new Account(…)`.");
    let (value, _) = refusal("let n = 3; n(1);");
    assert_eq!(value, "`n` has type `i32`, which is not a function");
}

/// The operand at fault decides the advice.
#[test]
fn test_arithmetic_on_a_non_number_says_how_to_get_one() {
    let cases = [
        ("let n = \"4\" * 2;", "`s.toI32()`"),
        ("let n = 2 - true;", "`b ? 1 : 0`"),
        ("let t = spawn sleep(1); let n = t * 2;", "`await task`"),
    ];
    for (body, expected) in cases {
        let (message, hint) = refusal(body);
        assert!(hint.contains(expected), "{body}: {message} / {hint}");
    }
}

/// A class is named as it is written, and a type parameter by its own name.
#[test]
fn test_types_are_shown_as_the_source_writes_them() {
    let (message, _) = refusal("let a : Account = 3;");
    assert!(message.contains("`Account`"), "{message}");
    let errors = analyze_code(
        "class Box<Item> { v : Item; Box(v : Item) { self.v = v; }
            pub fn go(self) : i32 { return self.v.size(); } }
         fn main() : i32 { return 0; }",
    )
    .expect_err("a type parameter has no method of its own");
    assert!(
        errors[0].message.contains("a value of type `Item`"),
        "{errors:?}"
    );
}

/// The advice of a refused collection element is a program that compiles.
#[test]
fn test_collection_of_owners_offers_the_shared_form() {
    let program = |element: &str, value: &str| {
        format!(
            "use std::collections::arraylist::ArrayList;
             class Buf {{ pub data : i32[]; Buf() {{ self.data = new i32[2]; }} }}
             fn main() : i32 {{
                 let l = new ArrayList<{element}>();
                 l.add({value});
                 return 0;
             }}"
        )
    };
    let errors = analyze_code(&program("Buf", "new Buf()")).expect_err("nothing releases it");
    let hint = errors[0].hint.as_deref().unwrap_or_default();
    assert!(hint.contains("`Shared<Buf>`"), "{hint}");
    assert!(hint.contains("`share new Buf(…)`"), "{hint}");
    analyze_code(&program("Shared<Buf>", "share new Buf()")).expect("the form the hint gives");
}

/// A count and its noun agree.
#[test]
fn test_counts_agree_with_their_noun() {
    let cases = [
        (
            "let t = (1, 2); let (a, b, c) = t;",
            "gives 3 names, but the tuple has 2 elements",
        ),
        ("let t = (1, 2); let n = t.5;", "it has 2 elements"),
    ];
    for (body, expected) in cases {
        let (message, _) = refusal(body);
        assert!(message.contains(expected), "{body}: {message}");
    }
}
