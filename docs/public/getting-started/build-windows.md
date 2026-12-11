---
title: "Build the compiler on Windows"
description: "A complete, reproducible x86_64-pc-windows-msvc setup: Visual C++ build tools, the official LLVM 21 archive, the static CRT and the Windows SDK link paths."
tags: ["build", "windows", "llvm", "from-source"]
---

# Build the compiler on Windows

The Axle compiler requires LLVM 21 and a Rust toolchain. This guide covers a
complete, reproducible Windows (`x86_64-pc-windows-msvc`) setup.

## Prerequisites

### 1. Visual C++ Build Tools

Windows requires Microsoft Visual C++ build tools to compile Rust projects:

**Option A: Minimal Installation (Recommended)**
- Download from: https://visualstudio.microsoft.com/downloads/
- Select "Desktop development with C++"
- Install ~4 GB

**Option B: Visual Studio Community (Full IDE)**
- Download: https://visualstudio.microsoft.com/vs/community/
- Select "Desktop development with C++"
- Install ~30 GB

This also installs the Windows 10/11 SDK, whose `Lib` directory is needed by
the `+crt-static` link step (see [Configuration](#configuration)).

### 2. LLVM 21

Use the official prebuilt MSVC release archive. It is the one whose static
archives `llvm-sys` (`llvm21-1`) links against, and — importantly — it is built
with the **static CRT** (`/MT`).

```powershell
# Download and extract clang+llvm-21.1.8 for x86_64-pc-windows-msvc.
# (the .tar.xz release, NOT the LLVM-*.exe installer — the installer omits
#  the static libs/headers llvm-sys needs)
$url = "https://github.com/llvm/llvm-project/releases/download/llvmorg-21.1.8/clang+llvm-21.1.8-x86_64-pc-windows-msvc.tar.xz"
curl.exe -L -o llvm.tar.xz $url
tar -xf llvm.tar.xz -C C:\
# → C:\clang+llvm-21.1.8-x86_64-pc-windows-msvc
```

Point `LLVM_SYS_211_PREFIX` at the extracted root:

```powershell
$env:LLVM_SYS_211_PREFIX = "C:\clang+llvm-21.1.8-x86_64-pc-windows-msvc"
& "$env:LLVM_SYS_211_PREFIX\bin\llvm-config.exe" --version   # → 21.1.8
```

Nothing else comes with it. That release was built with libxml2 and does not
ship it, and the build handles both halves: the one LLVM component that needs
libxml2 — the manifest merger LLD links — is replaced by
`axle_codegen_llvm_kernel`'s LLD shim with LLVM's own no-libxml2 version (the
compiler never merges manifests), and the empty `libxml2s.lib` that
`llvm-config --system-libs` names is written by that crate's build script. No
libxml2 to install, and no stub to create by hand.

### 3. Rust Toolchain

```powershell
# Download from https://rustup.rs/
rustup default stable
rustup update
```

## Configuration

### Environment variable

```powershell
# Persist LLVM_SYS_211_PREFIX for future shells.
[Environment]::SetEnvironmentVariable(
  "LLVM_SYS_211_PREFIX",
  "C:\clang+llvm-21.1.8-x86_64-pc-windows-msvc",
  "User")
```

### `.cargo/config.toml` (static CRT + Windows SDK lib paths)

The LLVM 21 libraries are built against the static release CRT (`/MT`). Rust
links the dynamic CRT (`/MD`) by default; mixing the two puts two C runtimes
(two heaps) in one process, and a string LLVM allocates
(`LLVMPrintModuleToString`, the `LLVMVerifyModule` message) is then freed by
`LLVMDisposeMessage` on the wrong heap — a guaranteed access violation on
every `Module::verify()` / `print_to_string()`. The fix is to link Rust with
`+crt-static` too, so both sides share one heap.

`+crt-static` also makes `llvm-sys` request the Windows system import libs and
the static ucrt as *static* libraries, which rustc resolves only from explicit
`-L native=` directories (it does not consult `%LIB%`). The repo already ships
`.cargo/config.toml` with these settings:

```toml
[target.x86_64-pc-windows-msvc]
rustflags = [
    "-C", "target-feature=+crt-static",
    "-L", "native=C:/Program Files (x86)/Windows Kits/10/Lib/10.0.26100.0/um/x64",
    "-L", "native=C:/Program Files (x86)/Windows Kits/10/Lib/10.0.26100.0/ucrt/x64",
]
```

> **Host-specific:** the SDK version segment `10.0.26100.0` must match the
> Windows SDK actually installed on your machine. List what you have with:
>
> ```powershell
> Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\Lib"
> ```
>
> and edit both `-L native=` lines to the version you find.

## Building

```powershell
cargo --version
rustup show

# Build entire workspace
cargo build --workspace

# Run all tests
cargo test --workspace

# Build optimized release
cargo build --release --workspace
```

## Troubleshooting

### Error: `link.exe` not found
- Ensure Visual C++ Build Tools are installed (not just the VS installer)
- Verify `VCToolsVersion` is set correctly
- Run: `cargo clean && cargo build` to rebuild

### Error: LLVM not found
- Check `LLVM_SYS_211_PREFIX` points at the extracted archive root
- Ensure LLVM 21 (not 18, 20, etc.) is installed
- Run: `& "$env:LLVM_SYS_211_PREFIX\bin\llvm-config.exe" --version`

### Crash on `Module::verify()` / access violation at link/run time
- The `+crt-static` rustflag is missing or overridden — confirm
  `.cargo/config.toml` is present and the `[target.x86_64-pc-windows-msvc]`
  block is active for your build

### Error: unresolved external symbol from ucrt / kernel32 / ws2_32
- The `-L native=` SDK version segment does not match your installed SDK;
  update it (see the host-specific note above)

## WSL2 Alternative

If Windows setup is problematic, use WSL2 (Windows Subsystem for Linux):

```bash
# In WSL2 bash
sudo apt-get install -y llvm-21 llvm-21-dev clang-21 build-essential pkg-config
export LLVM_SYS_211_PREFIX=/usr/lib/llvm-21
cargo build --workspace
```

## Notes

- Build times on Windows are generally slower than Linux/macOS
- Release builds take 2-3 minutes
- First build will take longer due to the LLVM static link
- Use `cargo build -p <crate>` to build individual crates quickly
