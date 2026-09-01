//! The refusal's wording — prose about a verdict already reached, not a
//! second verdict. It runs only once the resolver has refused.
pub fn field_not_visible(owner: &str, visibility: Visibility) -> String {
    match visibility {
        Visibility::Private => format!("only `{owner}` itself reaches it"),
        Visibility::Derived => format!("only `{owner}` and its derivations reach it"),
        Visibility::File => format!("only the file declaring `{owner}` reaches it"),
        Visibility::Crate => format!("only the crate declaring `{owner}` reaches it"),
        Visibility::Public => String::from("it is visible everywhere"),
    }
}
