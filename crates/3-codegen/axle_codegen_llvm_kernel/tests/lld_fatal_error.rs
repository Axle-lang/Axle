//! A fatal linker error comes back as an error value, in a process of its own.
//!
//! LLD separates an ordinary error, which it counts and reports, from a fatal
//! one, which leaves the driver at once. The second is the one that can end the
//! host process, and it also spends the linker for the rest of the process, so
//! this test cannot share a binary with the ones that link twice.

use std::fs;

use axle_codegen_llvm_kernel::machine::{lld_link, LldError, LldFlavor};

/// The magic every `ar` archive starts with. LLD reads a file by its magic, so
/// these bytes send the rest of the file to the archive reader.
const ARCHIVE_MAGIC: &[u8] = b"!<arch>\n";

/// Bytes no archive member header can be: the reader refuses them, and LLD
/// treats an unreadable archive as fatal.
const NOT_A_MEMBER_HEADER: &[u8] = b"this is not an archive member header, by a wide margin\n";

/// The test reaching its assertion is half the claim: a fatal error that ended
/// the process would end this one with no test result at all.
#[test]
fn test_link_fatal_error_returns_a_report_instead_of_ending_the_process() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let archive = scratch.path().join("malformed.lib");
    fs::write(&archive, [ARCHIVE_MAGIC, NOT_A_MEMBER_HEADER].concat())
        .expect("the malformed archive is written");
    let image = scratch.path().join("out.exe");

    let err = lld_link(
        LldFlavor::Coff,
        &[
            format!("/out:{}", image.display()),
            "/entry:main".to_string(),
            archive.display().to_string(),
        ],
    )
    .expect_err("a malformed archive cannot link");

    let report = match err {
        LldError::LinkFailed(report) | LldError::Unusable(report) => report,
    };
    assert!(
        report.contains("malformed.lib"),
        "the report must name the input LLD refused: {report}"
    );
    assert!(!image.exists(), "a refused link leaves no image behind");
}
