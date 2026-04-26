# Changelog

All notable changes to the Axle compiler are documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- GitLab CI pipeline producing `.deb` (Linux x86_64) and `.msi` (Windows x86_64).
- Cross-compile from Linux to Windows MSVC via `cargo-xwin` + prebuilt LLVM 18 Windows static libs.
- FHS-aware runtime library lookup: `axle` installed at `/usr/bin/axle` finds
  `libaxle_stdlib.a` / `libaxle_runtime.a` under `/usr/lib/axle/` automatically.

### Changed
- `find_axle_lib` search order extended with a 4th relocatable path
  (`<exe_dir>/../lib/axle/{lib_name}`) for FHS-style installs.

## [0.1.0] - TBD

Initial pre-release.
