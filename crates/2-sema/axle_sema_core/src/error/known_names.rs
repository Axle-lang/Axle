//! The names a refused one could have been, and the hint they give.
//!
//! Lowering collects them from its tables, because only it knows what is in
//! scope; this module decides what a reader is told: the name they meant when
//! one is near enough, else, for the members of a type, what the type does have.

use std::collections::BTreeSet;

use axle_common::edit_distance;

use super::SemanticError;

/// How many members a hint lists before it says how many it leaves out.
const LISTED_MEMBERS: usize = 24;

/// The names that would have been accepted where another was written. Sorted, so
/// that a hint reads the same from one run to the next.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct KnownNames {
    names: BTreeSet<String>,
}

impl<T: Into<String>> FromIterator<T> for KnownNames {
    fn from_iter<I: IntoIterator<Item = T>>(names: I) -> Self {
        Self {
            names: names
                .into_iter()
                .map(Into::into)
                .filter(|name| Self::can_be_written(name))
                .collect(),
        }
    }
}

impl KnownNames {
    /// Whether a program may write `name`: a `__` prefix is the compiler's, and
    /// an instance is registered under its whole spelling (`ArrayList<i32>`).
    fn can_be_written(name: &str) -> bool {
        !name.starts_with("__") && name.chars().all(|c| c.is_alphanumeric() || c == '_')
    }

    /// The name `written` most likely stands for.
    fn intended(&self, written: &str) -> Option<&str> {
        edit_distance::intended(written, self.names.iter().map(String::as_str))
    }

    /// The names as a list in backticks, or `None` when there are none.
    fn listing(&self) -> Option<String> {
        let shown: Vec<String> = self
            .names
            .iter()
            .take(LISTED_MEMBERS)
            .map(|name| format!("`{name}`"))
            .collect();
        let hidden = self.names.len() - shown.len();
        match (shown.is_empty(), hidden) {
            (true, _) => None,
            (false, 0) => Some(shown.join(", ")),
            (false, _) => Some(format!("{} and {hidden} more", shown.join(", "))),
        }
    }
}

impl SemanticError {
    /// Replace the hint by the name `written` stands for, when one of `known`
    /// is near enough. Otherwise the factory's own hint stays.
    pub fn suggesting(self, written: &str, known: &KnownNames) -> Self {
        match known.intended(written) {
            Some(name) => self.with_hint(format!("Did you mean `{name}`?")),
            None => self,
        }
    }

    /// [`Self::suggesting`] for a member of `owner`: with no near name, the hint
    /// lists what `owner` has, so the reader need not open its declaration.
    pub fn suggesting_member(self, written: &str, owner: &str, known: &KnownNames) -> Self {
        match (known.intended(written), known.listing()) {
            (Some(_), _) => self.suggesting(written, known),
            (None, Some(members)) => self.with_hint(format!("`{owner}` has {members}.")),
            (None, None) => self,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;

    fn hint_for(written: &str, known: &[&str]) -> String {
        let known: KnownNames = known.iter().copied().collect();
        SemanticError::method_not_found("Account", written, Span::new(0, 1))
            .suggesting_member(written, "Account", &known)
            .hint
            .expect("an unknown member always carries a hint")
    }

    #[test]
    fn test_suggesting_member_names_the_near_one() {
        assert_eq!(
            hint_for("deposite", &["deposit", "balance"]),
            "Did you mean `deposit`?"
        );
    }

    #[test]
    fn test_suggesting_member_lists_the_others_in_order() {
        assert_eq!(
            hint_for("fly", &["deposit", "balance"]),
            "`Account` has `balance`, `deposit`."
        );
    }

    #[test]
    fn test_suggesting_member_keeps_the_own_hint_when_nothing_is_known() {
        assert!(hint_for("fly", &[]).contains("declare it"));
    }

    #[test]
    fn test_known_names_leave_out_what_a_program_cannot_write() {
        assert!(hint_for("fly", &["__ctor", "ArrayList<i32>"]).contains("declare it"));
    }

    #[test]
    fn test_listing_says_how_many_it_leaves_out() {
        let known: KnownNames = (0..LISTED_MEMBERS + 3)
            .map(|i| format!("m{i:02}"))
            .collect();
        let listing = known.listing().expect("a filled set is listed");
        assert!(listing.ends_with("and 3 more"), "{listing}");
    }
}
