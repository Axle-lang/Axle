//! JSON serialiser for [`super::BenchReport`]. Stable schema —
//! `schema_version` lets external consumers gate.

use super::BenchReport;
use crate::error::msg;
use crate::error::BenchError;

/// Pretty-printed JSON. Wraps `serde_json::to_string_pretty` so the
/// error type is `BenchError` rather than `serde_json::Error`,
/// uniform with the rest of the public API.
pub(super) fn serialise(report: &BenchReport) -> Result<String, BenchError> {
    serde_json::to_string_pretty(report)
        .map_err(|e| BenchError::FlamegraphFailed(msg::json_serialize_failed(e)))
}
