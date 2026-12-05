//! The formatter configuration a request runs under.
//!
//! A buffer inside a project is formatted under the project's `[fmt]` table —
//! the one conversion `axle fmt` shares, so the two cannot disagree on what
//! "formatted" means. A buffer with no file behind it has no project: it takes
//! the documented defaults with the client's indentation preference folded in.
//!
//! Entry: the buffer's path and the client preference. Exit: a config, or the
//! refusal naming the unreadable `[fmt]` key.

use std::path::Path;

use axle_fmt::FmtConfig;

use super::request::{ClientFormatting, FormatRefusal};

impl ClientFormatting {
    /// The config for a buffer at `path`, this preference applying only when
    /// no project owns the buffer.
    pub(crate) fn config_for(self, path: Option<&Path>) -> Result<FmtConfig, FormatRefusal> {
        let Some(path) = path else {
            return Ok(self.applied_to(FmtConfig::default()));
        };
        axle_fmt::config_for_file(path).map_err(|refusal| FormatRefusal::Config {
            message: refusal.to_string(),
        })
    }
}
