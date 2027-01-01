//! Server shell: the `tower-lsp` trait impl, its request bodies, capability
//! advertisement, the re-analysis backlog with its workers, and logging setup.

pub(crate) mod backlog;
pub(crate) mod capabilities;
pub(crate) mod client_refresh;
pub(crate) mod dispatch;
pub mod logging;
pub(crate) mod reanalysis;
pub(crate) mod requests;
pub(crate) mod requests_nav;
pub(crate) mod retention;
#[allow(
    clippy::module_inception,
    reason = "the file holds the server type of the same name; the folder groups its satellites"
)]
mod server;

pub use server::AxleLanguageServer;
