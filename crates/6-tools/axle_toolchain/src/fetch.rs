//! Download the libraries and lay them out as a sysroot.
//!
//! The work is `xwin`'s: it reads Visual Studio's own package manifest, keeps
//! the packages a link needs, downloads and unpacks them, and writes the
//! layout the compiler reads (`crt/lib/<arch>`, `sdk/lib/um/<arch>`,
//! `sdk/lib/ucrt/<arch>`). This module chooses what to ask it for: one
//! architecture, the desktop variant, and the **library** payloads only — a
//! link reads no header, and the headers are most of the download.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use xwin::manifest::{self, PackageManifest};
use xwin::util::ProgressTarget;
use xwin::{Arch, Ctx, Ops, Payload, PayloadKind, SplatConfig, Variant, WorkItem};

/// The architecture fetched when none is named.
pub(crate) const DEFAULT_ARCH: &str = "x86_64";

/// The Visual Studio manifest generation asked for, and its channel.
const MANIFEST_VERSION: u8 = 17;
const MANIFEST_CHANNEL: &str = "release";

/// How long one response body may take, and how often a download is retried.
const RECEIVE_TIMEOUT: Duration = Duration::from_secs(60);
const HTTP_RETRIES: u8 = 3;

/// One progress line: what is being fetched, how long, how much.
const PROGRESS_TEMPLATE: &str =
    "{spinner:.green} {prefix:.bold} [{elapsed}] {wide_bar:.green} {bytes}/{total_bytes} {msg}";

/// Why a sysroot was not installed.
#[derive(Debug)]
pub(crate) enum InstallError {
    /// The licence was not accepted.
    LicenseDeclined,
    /// The licence answer could not be read.
    Terminal(String),
    /// The architecture named is not one the libraries exist for.
    UnknownArch(String),
    /// The output directory cannot be written as UTF-8 text, which the
    /// unpacker requires.
    OutputNotUtf8(PathBuf),
    /// The download, the unpacking or the layout failed; carries the report.
    Fetch(String),
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LicenseDeclined => {
                f.write_str("the licence was not accepted; nothing was downloaded")
            }
            Self::Terminal(report) => write!(f, "the licence answer could not be read: {report}"),
            Self::UnknownArch(arch) => {
                write!(
                    f,
                    "unknown architecture `{arch}`; expected x86_64 or aarch64"
                )
            }
            Self::OutputNotUtf8(path) => {
                write!(f, "the output path {} is not valid UTF-8", path.display())
            }
            Self::Fetch(report) => write!(f, "the libraries could not be installed: {report}"),
        }
    }
}

/// What xwin reports, flattened with its causes: its error type is not part of
/// this binary's vocabulary.
fn fetch_error(report: impl fmt::Display) -> InstallError {
    InstallError::Fetch(format!("{report:#}"))
}

/// One sysroot to produce.
pub(crate) struct InstallRequest {
    output: xwin::PathBuf,
    arch: Arch,
}

impl InstallRequest {
    /// The request for `arch` into `output`, refused before any network use
    /// when either cannot be served.
    pub(crate) fn new(output: PathBuf, arch: &str) -> Result<Self, InstallError> {
        let arch = match arch {
            "x86_64" => Arch::X86_64,
            "aarch64" => Arch::Aarch64,
            other => return Err(InstallError::UnknownArch(other.to_string())),
        };
        let output = xwin::PathBuf::from_path_buf(output).map_err(InstallError::OutputNotUtf8)?;
        Ok(Self { output, arch })
    }

    /// Download, unpack and lay out the libraries.
    pub(crate) fn fetch(self) -> Result<(), InstallError> {
        let draw_target = ProgressTarget::Stdout;
        let ctx = Ctx::with_temp(draw_target, http_client(), HTTP_RETRIES).map_err(fetch_error)?;
        let ctx = Arc::new(ctx);

        let packages = package_manifest(&ctx, draw_target)?;
        let arches = self.arch as u32;
        let variants = Variant::Desktop as u32;
        let pruned = xwin::prune_pkg_list(&packages, arches, variants, false, false, None, None)
            .map_err(fetch_error)?;

        let progress = MultiProgress::with_draw_target(draw_target.into());
        let work_items = pruned
            .payloads
            .into_iter()
            .filter(|payload| serves_a_link(payload.kind))
            .map(|payload| work_item(&progress, draw_target, payload))
            .collect::<Result<Vec<_>, _>>()?;
        progress.set_move_cursor(true);

        let layout = Ops::Splat(SplatConfig {
            include_debug_libs: false,
            include_debug_symbols: false,
            // Symbolic links paper over case differences on a case-sensitive
            // file system; the copy below leaves nothing for them to point at
            // once the download cache is gone.
            enable_symlinks: false,
            preserve_ms_arch_notation: false,
            use_winsysroot_style: false,
            output: self.output,
            map: None,
            // The cache is a temporary directory: the files must outlive it.
            copy: true,
        });

        // On a thread of its own, the way xwin's own driver runs it.
        let crt_version = pruned.crt_version;
        let sdk_version = pruned.sdk_version;
        let vcr_version = pruned.vcr_version;
        let packages = packages.packages;
        let worker = thread::spawn(move || {
            ctx.execute(
                packages,
                work_items,
                crt_version,
                sdk_version,
                vcr_version,
                arches,
                variants,
                layout,
            )
        });
        match worker.join() {
            Ok(outcome) => outcome.map_err(fetch_error),
            Err(_) => Err(InstallError::Fetch(
                "the download worker stopped unexpectedly".to_string(),
            )),
        }
    }
}

/// `true` for the payloads a link reads: import libraries, never headers.
fn serves_a_link(kind: PayloadKind) -> bool {
    match kind {
        PayloadKind::CrtLibs | PayloadKind::SdkLibs | PayloadKind::Ucrt => true,
        PayloadKind::CrtHeaders
        | PayloadKind::AtlHeaders
        | PayloadKind::AtlLibs
        | PayloadKind::SdkHeaders
        | PayloadKind::SdkStoreLibs
        | PayloadKind::VcrDebug => false,
    }
}

/// The client every download goes through: the platform's own certificate
/// store, so a corporate proxy's root is honoured.
fn http_client() -> xwin::ureq::Agent {
    let tls = xwin::ureq::tls::TlsConfig::builder()
        .root_certs(xwin::ureq::tls::RootCerts::PlatformVerifier)
        .build();
    xwin::ureq::config::Config::builder()
        .timeout_recv_body(Some(RECEIVE_TIMEOUT))
        .tls_config(tls)
        .build()
        .new_agent()
}

/// Visual Studio's package manifest, fetched through `ctx`.
fn package_manifest(
    ctx: &Ctx,
    draw_target: ProgressTarget,
) -> Result<PackageManifest, InstallError> {
    let bar = ProgressBar::with_draw_target(Some(0), draw_target.into()).with_style(bar_style()?);
    bar.set_prefix("Manifest");
    bar.set_message("downloading");
    let channel = manifest::get_manifest(ctx, MANIFEST_VERSION, MANIFEST_CHANNEL, bar.clone())
        .map_err(fetch_error)?;
    let packages =
        manifest::get_package_manifest(ctx, &channel, bar.clone()).map_err(fetch_error)?;
    bar.finish_with_message("downloaded");
    Ok(packages)
}

/// One payload with the progress line it reports through.
fn work_item(
    progress: &MultiProgress,
    draw_target: ProgressTarget,
    payload: Payload,
) -> Result<WorkItem, InstallError> {
    let bar = ProgressBar::with_draw_target(Some(0), draw_target.into())
        .with_prefix(payload.filename.to_string())
        .with_style(bar_style()?);
    Ok(WorkItem {
        progress: progress.add(bar),
        payload: Arc::new(payload),
    })
}

fn bar_style() -> Result<ProgressStyle, InstallError> {
    ProgressStyle::default_bar()
        .template(PROGRESS_TEMPLATE)
        .map_err(fetch_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_install_request_known_architectures_are_accepted() {
        for arch in ["x86_64", "aarch64"] {
            assert!(InstallRequest::new(PathBuf::from("out"), arch).is_ok());
        }
    }

    #[test]
    fn test_install_request_unknown_architecture_is_refused_by_name() {
        let refusal = InstallRequest::new(PathBuf::from("out"), "riscv64")
            .err()
            .expect("riscv64 has no Windows libraries");

        assert!(refusal.to_string().contains("riscv64"), "{refusal}");
    }

    /// Only what a link reads is downloaded: the headers are most of the
    /// weight and no link opens one.
    #[test]
    fn test_serves_a_link_keeps_libraries_and_drops_headers() {
        assert!(serves_a_link(PayloadKind::CrtLibs));
        assert!(serves_a_link(PayloadKind::SdkLibs));
        assert!(serves_a_link(PayloadKind::Ucrt));
        assert!(!serves_a_link(PayloadKind::CrtHeaders));
        assert!(!serves_a_link(PayloadKind::SdkHeaders));
    }
}
