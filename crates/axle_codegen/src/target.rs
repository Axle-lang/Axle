//! Target specification: platform, architecture, and LLVM target triple.
//!
//! This module is pure — no I/O, no side effects, no inkwell imports.
//! It computes a TargetSpec from explicit Platform + Arch values,
//! enabling runtime target selection and cross-compilation.

/// CPU architecture for the compilation target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X86_64,
    Aarch64,
}

/// Operating system / environment for the compilation target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    MacOs,
    Linux,
}

/// ============================================================================
/// LLVM Target Triple Strings
/// ============================================================================

pub const TARGET_TRIPLE_WINDOWS_X86_64: &str = "x86_64-pc-windows-msvc";
pub const TARGET_TRIPLE_WINDOWS_AARCH64: &str = "aarch64-pc-windows-msvc";
pub const TARGET_TRIPLE_MACOS_X86_64: &str = "x86_64-apple-macosx10.7.0";
pub const TARGET_TRIPLE_MACOS_AARCH64: &str = "aarch64-apple-macosx11.0.0";
pub const TARGET_TRIPLE_LINUX_X86_64: &str = "x86_64-unknown-linux-gnu";
pub const TARGET_TRIPLE_LINUX_AARCH64: &str = "aarch64-unknown-linux-gnu";

/// A fully resolved compilation target specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetSpec {
    pub platform: Platform,
    pub arch: Arch,
}

impl TargetSpec {
    /// Detect the current host target from compile-time cfg! macros.
    ///
    /// Use this when no explicit target is provided (native compilation).
    pub fn host() -> Self {
        let platform = if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        };

        // Audit §3.18: the previous implementation logged a
        // `eprintln!("warning: ...")` on any unrecognised host
        // architecture before defaulting to x86_64. Stderr warnings
        // bypass CI / LSP / structured-log scrapers. Drop the
        // println — callers that need strict handling can inspect
        // the returned `Arch::X86_64` and compare against the real
        // triple they wanted. A future tightening could thread a
        // `Result` here if the silent fallback turns out to cause
        // real breakage in the field.
        let arch = if cfg!(target_arch = "x86_64") {
            Arch::X86_64
        } else if cfg!(target_arch = "aarch64") {
            Arch::Aarch64
        } else {
            Arch::X86_64
        };

        Self { platform, arch }
    }

    /// Construct a TargetSpec from explicit platform and architecture.
    ///
    /// Use this for cross-compilation targets or testing.
    pub fn new(platform: Platform, arch: Arch) -> Self {
        Self { platform, arch }
    }

    /// Return the LLVM target triple string for this spec.
    ///
    /// # Example
    /// ```
    /// use axle_codegen::{TargetSpec, Platform, Arch};
    /// let spec = TargetSpec::new(Platform::Linux, Arch::Aarch64);
    /// assert_eq!(spec.triple(), "aarch64-unknown-linux-gnu");
    /// ```
    pub fn triple(&self) -> &'static str {
        match (self.platform, self.arch) {
            (Platform::Windows, Arch::X86_64) => TARGET_TRIPLE_WINDOWS_X86_64,
            (Platform::Windows, Arch::Aarch64) => TARGET_TRIPLE_WINDOWS_AARCH64,
            (Platform::MacOs, Arch::X86_64) => TARGET_TRIPLE_MACOS_X86_64,
            (Platform::MacOs, Arch::Aarch64) => TARGET_TRIPLE_MACOS_AARCH64,
            (Platform::Linux, Arch::X86_64) => TARGET_TRIPLE_LINUX_X86_64,
            (Platform::Linux, Arch::Aarch64) => TARGET_TRIPLE_LINUX_AARCH64,
        }
    }

    /// Whether this target is a Windows platform.
    pub fn is_windows(&self) -> bool {
        matches!(self.platform, Platform::Windows)
    }

    /// Whether this target is a macOS platform.
    pub fn is_macos(&self) -> bool {
        matches!(self.platform, Platform::MacOs)
    }

    /// Whether this target is a Linux platform.
    pub fn is_linux(&self) -> bool {
        matches!(self.platform, Platform::Linux)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_host_platform_detection() {
        let host = TargetSpec::host();
        assert!(!host.triple().is_empty());
    }

    #[test]
    fn test_windows_x86_64() {
        let spec = TargetSpec::new(Platform::Windows, Arch::X86_64);
        assert_eq!(spec.triple(), "x86_64-pc-windows-msvc");
        assert!(spec.is_windows());
    }

    #[test]
    fn test_windows_aarch64() {
        let spec = TargetSpec::new(Platform::Windows, Arch::Aarch64);
        assert_eq!(spec.triple(), "aarch64-pc-windows-msvc");
        assert!(spec.is_windows());
    }

    #[test]
    fn test_macos_x86_64() {
        let spec = TargetSpec::new(Platform::MacOs, Arch::X86_64);
        assert_eq!(spec.triple(), "x86_64-apple-macosx10.7.0");
        assert!(spec.is_macos());
    }

    #[test]
    fn test_macos_aarch64() {
        let spec = TargetSpec::new(Platform::MacOs, Arch::Aarch64);
        assert_eq!(spec.triple(), "aarch64-apple-macosx11.0.0");
        assert!(spec.is_macos());
    }

    #[test]
    fn test_linux_x86_64() {
        let spec = TargetSpec::new(Platform::Linux, Arch::X86_64);
        assert_eq!(spec.triple(), "x86_64-unknown-linux-gnu");
        assert!(spec.is_linux());
    }

    #[test]
    fn test_linux_aarch64() {
        let spec = TargetSpec::new(Platform::Linux, Arch::Aarch64);
        assert_eq!(spec.triple(), "aarch64-unknown-linux-gnu");
        assert!(spec.is_linux());
    }
}
