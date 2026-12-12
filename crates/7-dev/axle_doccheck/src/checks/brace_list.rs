//! A brace list inside a path span: `src/{a, b}` names `src/a` and `src/b`.
//!
//! A page writes several siblings as one span, and each of them is a claim
//! that a file or folder exists. Left unexpanded the span is a shape nobody
//! resolves, and a folder that moves leaves the whole list dead in silence.
//!
//! Entry: one span, as written. Exit: every path it names, or none when the
//! braces are not lists of names — a single `{name}` is a variable, and an
//! unbalanced group is a shape this module does not guess at. A list inside a
//! list (`{a/{x, y}, b}`) is expanded from the inside out.

/// The most paths one span may name before it is read as a shape: a product
/// of groups beyond it is a pattern, not an enumeration somebody wrote out.
const MAX_EXPANSIONS: usize = 64;

/// One `{a, b}` group of a span, with what stands on each side of it.
struct BraceGroup<'a> {
    before: &'a str,
    alternatives: Vec<&'a str>,
    after: &'a str,
}

impl<'a> BraceGroup<'a> {
    /// The innermost group of `span` that closes first, when it is a list:
    /// opened before it closes, and holding a comma.
    fn innermost_in(span: &'a str) -> Option<Self> {
        let close = span.find('}')?;
        let open = span[..close].rfind('{')?;
        let body = &span[open + 1..close];
        match body.contains(',') {
            false => None,
            true => Some(Self {
                before: &span[..open],
                alternatives: body.split(',').map(str::trim).collect(),
                after: &span[close + 1..],
            }),
        }
    }
}

/// Every path `span` names, each once: itself when it holds no brace, one per
/// alternative when it holds lists, none when its braces are not lists.
pub fn expand(span: &str) -> Vec<String> {
    let mut pending = vec![span.to_string()];
    let mut done = Vec::new();
    while let Some(next) = pending.pop() {
        if !next.contains(['{', '}']) {
            done.push(next);
            continue;
        }
        let Some(group) = BraceGroup::innermost_in(&next) else {
            return Vec::new();
        };
        pending.extend(
            group
                .alternatives
                .iter()
                .map(|alternative| format!("{}{alternative}{}", group.before, group.after)),
        );
        if pending.len() + done.len() > MAX_EXPANSIONS {
            return Vec::new();
        }
    }
    // A sibling of a nested list is reached once per leaf of that list.
    done.sort();
    done.dedup();
    done
}

#[cfg(test)]
mod tests {
    use super::expand;

    fn sorted(span: &str) -> Vec<String> {
        let mut paths = expand(span);
        paths.sort();
        paths
    }

    #[test]
    fn test_expand_a_span_without_braces_names_itself() {
        assert_eq!(expand("crates/a/src/x.rs"), ["crates/a/src/x.rs"]);
    }

    #[test]
    fn test_expand_a_list_names_one_path_per_alternative() {
        assert_eq!(
            sorted("crates/a/src/{x, y}/mod.rs"),
            ["crates/a/src/x/mod.rs", "crates/a/src/y/mod.rs"]
        );
    }

    #[test]
    fn test_expand_two_lists_names_their_product() {
        assert_eq!(
            sorted("a/{b,c}/{d,e}"),
            ["a/b/d", "a/b/e", "a/c/d", "a/c/e"]
        );
    }

    #[test]
    fn test_expand_an_empty_alternative_names_the_bare_stem() {
        assert_eq!(
            sorted("a/compose{,_tests}.rs"),
            ["a/compose.rs", "a/compose_tests.rs"]
        );
    }

    #[test]
    fn test_expand_a_single_name_in_braces_is_a_variable_and_names_nothing() {
        assert!(expand("tests/samples/{name}/main.axle").is_empty());
    }

    #[test]
    fn test_expand_a_list_inside_a_list_names_every_leaf() {
        assert_eq!(sorted("a/{b/{x, y}, c}"), ["a/b/x", "a/b/y", "a/c"]);
    }

    #[test]
    fn test_expand_an_unbalanced_group_names_nothing() {
        assert!(expand("a/{b,c").is_empty());
        assert!(expand("a/b,c}").is_empty());
    }

    #[test]
    fn test_expand_a_product_past_the_ceiling_names_nothing() {
        let span = "{a,b,c,d,e}/".repeat(4);
        assert!(expand(&span).is_empty());
    }
}
