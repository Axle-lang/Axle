//! Which attributes already decide a function's exported symbol.
//!
//! `#[axle_native]` emits `#[no_mangle]` itself, so any attribute that names
//! the symbol would leave two export attributes on the expansion — an error
//! rustc reports on tokens the user never wrote. The check therefore covers
//! every spelling: bare, `export_name = "…"`, and the `unsafe(…)` wrapper the
//! 2024 edition requires.

use syn::punctuated::Punctuated;
use syn::token::Comma;
use syn::{Attribute, Meta};

/// Whether `attr` is `no_mangle` or `export_name`, bare or inside `unsafe(…)`.
pub(crate) fn is_export_attribute(attr: &Attribute) -> bool {
    let path = attr.path();
    if names_export(path) {
        return true;
    }
    path.is_ident("unsafe")
        && attr
            .parse_args_with(Punctuated::<Meta, Comma>::parse_terminated)
            .is_ok_and(|inner| inner.iter().any(|meta| names_export(meta.path())))
}

/// Whether `path` is one of the two attribute names that fix a symbol.
fn names_export(path: &syn::Path) -> bool {
    path.is_ident("no_mangle") || path.is_ident("export_name")
}

#[cfg(test)]
mod tests {
    use syn::parse_quote;

    use super::*;

    #[test]
    fn test_is_export_attribute_recognises_every_spelling() {
        let spellings: [Attribute; 4] = [
            parse_quote!(#[no_mangle]),
            parse_quote!(#[export_name = "sym"]),
            parse_quote!(#[unsafe(no_mangle)]),
            parse_quote!(#[unsafe(export_name = "sym")]),
        ];
        let paired: Attribute = parse_quote!(#[unsafe(no_mangle, link_section = "x")]);
        assert!(is_export_attribute(&paired), "{paired:?}");
        for attr in &spellings {
            assert!(is_export_attribute(attr), "{attr:?}");
        }
    }

    #[test]
    fn test_is_export_attribute_leaves_other_attributes_alone() {
        let others: [Attribute; 3] = [
            parse_quote!(#[inline]),
            parse_quote!(#[allow(dead_code)]),
            parse_quote!(#[unsafe(other)]),
        ];
        for attr in &others {
            assert!(!is_export_attribute(attr), "{attr:?}");
        }
    }
}
