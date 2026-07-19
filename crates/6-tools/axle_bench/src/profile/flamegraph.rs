//! Inferno fold + flamegraph SVG renderer, shared by the Linux and
//! Windows profilers.

use crate::consts::FLAMEGRAPH_TITLE;
use crate::error::msg;
use crate::error::BenchError;
use std::path::Path;

#[cfg(target_os = "linux")]
pub(super) fn fold_perf_script(perf_output: &[u8]) -> Result<String, BenchError> {
    use inferno::collapse::perf::Folder;
    use inferno::collapse::Collapse;

    let mut folder = Folder::default();
    let mut out = Vec::new();
    folder
        .collapse(perf_output, &mut out)
        .map_err(|e| BenchError::FlamegraphFailed(msg::perf_folder_failed(e)))?;
    String::from_utf8(out).map_err(|e| BenchError::FlamegraphFailed(e.to_string()))
}

#[cfg(target_os = "windows")]
pub(super) fn fold_dtrace(dtrace_output: &[u8]) -> Result<String, BenchError> {
    use inferno::collapse::dtrace::Folder;
    use inferno::collapse::Collapse;

    let mut folder = Folder::default();
    let mut out = Vec::new();
    folder
        .collapse(dtrace_output, &mut out)
        .map_err(|e| BenchError::FlamegraphFailed(msg::dtrace_folder_failed(e)))?;
    String::from_utf8(out).map_err(|e| BenchError::FlamegraphFailed(e.to_string()))
}

pub(super) fn render_svg(folded: &str, out: &Path) -> Result<(), BenchError> {
    use inferno::flamegraph::{from_lines, Options};

    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let file = std::fs::File::create(out)?;
    let mut opts = Options::default();
    opts.title = FLAMEGRAPH_TITLE.to_string();
    let lines = folded.lines();
    from_lines(&mut opts, lines, file)
        .map_err(|e| BenchError::FlamegraphFailed(msg::inferno_failed(e)))?;
    Ok(())
}
