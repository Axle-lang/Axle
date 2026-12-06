//! The function shapes `#[axle_native]` refuses before expanding.
//!
//! The expansion is `#[no_mangle] pub extern "C" <signature>`, so a
//! qualifier that must precede `extern`, a generic parameter that has no
//! C symbol, or an export attribute of the caller's own would turn the
//! expansion into an error rustc reports on tokens the user never wrote.
//! Each refusal names the offending token instead.

use syn::{Error, ItemFn, Safety};

use crate::error::{
    ERR_ASYNC, ERR_CONST, ERR_DUP_EXPORT, ERR_EXPLICIT_ABI, ERR_GENERIC, ERR_UNSAFE,
};
use crate::export_attribute::is_export_attribute;

/// The first reason `func` cannot be wrapped, spanned on the offending
/// token, or `None` when the expansion is valid.
pub(crate) fn first_refusal(func: &ItemFn) -> Option<Error> {
    let sig = &func.sig;
    if let Some(token) = &sig.asyncness {
        return Some(Error::new_spanned(token, ERR_ASYNC));
    }
    if let Some(token) = &sig.constness {
        return Some(Error::new_spanned(token, ERR_CONST));
    }
    match &sig.safety {
        Safety::Unsafe(token) => return Some(Error::new_spanned(token, ERR_UNSAFE)),
        Safety::Safe(_) | Safety::Default => {}
    }
    if let Some(abi) = &sig.abi {
        return Some(Error::new_spanned(abi, ERR_EXPLICIT_ABI));
    }
    if !sig.generics.params.is_empty() {
        return Some(Error::new_spanned(&sig.generics, ERR_GENERIC));
    }
    func.attrs
        .iter()
        .find(|attr| is_export_attribute(attr))
        .map(|attr| Error::new_spanned(attr, ERR_DUP_EXPORT))
}

#[cfg(test)]
mod tests {
    use syn::parse_quote;

    use super::*;

    fn refusal_message(func: ItemFn) -> Option<String> {
        first_refusal(&func).map(|error| error.to_string())
    }

    #[test]
    fn test_first_refusal_plain_function_is_accepted() {
        let func: ItemFn = parse_quote!(
            fn shim(x: i32) -> i32 {
                x
            }
        );
        assert_eq!(refusal_message(func), None);
    }

    #[test]
    fn test_first_refusal_async_const_unsafe_are_refused_by_name() {
        let cases: [(ItemFn, &str); 3] = [
            (
                parse_quote!(
                    async fn shim() {}
                ),
                ERR_ASYNC,
            ),
            (
                parse_quote!(
                    const fn shim() {}
                ),
                ERR_CONST,
            ),
            (
                parse_quote!(
                    unsafe fn shim() {}
                ),
                ERR_UNSAFE,
            ),
        ];
        for (func, expected) in cases {
            assert_eq!(refusal_message(func).as_deref(), Some(expected));
        }
    }

    #[test]
    fn test_first_refusal_explicit_abi_and_generics_are_refused() {
        let abi: ItemFn = parse_quote!(
            extern "C" fn shim() {}
        );
        let generic: ItemFn = parse_quote!(
            fn shim<T>(x: T) {}
        );
        assert_eq!(refusal_message(abi).as_deref(), Some(ERR_EXPLICIT_ABI));
        assert_eq!(refusal_message(generic).as_deref(), Some(ERR_GENERIC));
    }

    #[test]
    fn test_first_refusal_own_export_attribute_is_refused() {
        let func: ItemFn = parse_quote!(
            #[no_mangle]
            fn shim() {}
        );
        assert_eq!(refusal_message(func).as_deref(), Some(ERR_DUP_EXPORT));
    }
}
