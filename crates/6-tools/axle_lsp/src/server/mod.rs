//! Server shell: the `tower-lsp` trait impl, its request bodies, capability
//! advertisement, the debounced re-analysis dispatch and logging setup.

pub(crate) mod capabilities;
pub(crate) mod dispatch;
pub mod logging;
pub(crate) mod requests;
pub(crate) mod requests_nav;
#[allow(
    clippy::module_inception,
    reason = "the file holds the server type of the same name; the folder groups its satellites"
)]
mod server;

pub use server::AxleLanguageServer;
