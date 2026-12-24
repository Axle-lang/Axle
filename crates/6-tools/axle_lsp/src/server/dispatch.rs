//! The panic-trapping document accessor every handler goes through. Kept
//! out of [`super::AxleLanguageServer`] so the dispatcher stays pure trait routing.

use std::any::Any;
use std::panic::{self, AssertUnwindSafe};

use tower_lsp::lsp_types::Url;

use super::AxleLanguageServer;
use crate::session::document::Document;

impl AxleLanguageServer {
    /// Run `f` against the cached document, trapping panics. Returns the
    /// fallback value if the document is unknown or `f` panics.
    pub(crate) fn with_doc<R>(&self, uri: &Url, fallback: R, f: impl FnOnce(&Document) -> R) -> R {
        let Some(doc) = self.documents.get(uri) else {
            return fallback;
        };
        // `AssertUnwindSafe` is sound here: DashMap shards use
        // non-poisonable `RwLock`s, so the read guard held across `f`
        // drops cleanly on unwind without leaving the map inconsistent.
        trapped(|| f(&doc)).unwrap_or_else(|reason| {
            tracing::error!(?uri, %reason, "handler panicked");
            fallback
        })
    }
}

/// Run `f`, turning a panic into the text it carried.
///
/// The one door through which a notification handler or a blocking analysis
/// runs code that reads a buffer it did not validate: a crash there would end
/// the handler's task, and the editor would keep what it last showed.
pub(crate) fn trapped<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    panic::catch_unwind(AssertUnwindSafe(f)).map_err(|payload| panic_message(&*payload))
}

/// The text a panic carried, for the log. A `Box<dyn Any>` payload debug-prints
/// as `Any { .. }`, which hides the one thing a crash report needs.
pub(crate) fn panic_message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-text panic payload".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_panic_message_reads_str_and_string_payloads() {
        let literal = panic::catch_unwind(|| panic!("static reason")).expect_err("panics");
        assert_eq!(panic_message(&*literal), "static reason");
        let formatted =
            panic::catch_unwind(|| panic!("{}", String::from("owned reason"))).expect_err("panics");
        assert_eq!(panic_message(&*formatted), "owned reason");
    }

    #[test]
    fn test_trapped_returns_the_panic_text_and_passes_a_value_through() {
        assert_eq!(trapped(|| 3), Ok(3));
        assert_eq!(
            trapped(|| -> u32 { panic!("buffer shape") }),
            Err("buffer shape".to_string())
        );
    }

    #[test]
    fn test_panic_message_non_text_payload_has_a_placeholder() {
        let opaque: Box<dyn Any + Send> = Box::new(7_u32);
        assert_eq!(panic_message(&*opaque), "non-text panic payload");
    }
}
