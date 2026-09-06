# Setup Axle Compiler on Windows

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

#### The `libxml2s.lib` stub

LLVM 21 (unlike 18) is built with libxml2, so `llvm-config --system-libs`
reports `libxml2s.lib`. The Windows release archive does **not** bundle that
file, so the link fails with `could not open 'libxml2s.lib'`. That check is on
the file's *existence*, so a zero-member archive satisfies it:

```powershell
# 8 magic bytes = an empty ar archive the linker accepts.
"!<arch>`n" | Out-File -NoNewline -Encoding ascii `
  "$env:LLVM_SYS_211_PREFIX\lib\libxml2s.lib"
```

The stub defines nothing, and that was harmless only for as long as nothing
referenced libxml2. Something now does — see the next step.

### 3. A real static libxml2

The compiler **links LLD** rather than spawning it, which is what lets a
compiled program be produced with no `lld-link.exe` on the `PATH`. Linking
`lldCOFF` pulls LLVM's manifest merger (the machinery behind `lld-link
/manifest`), which is built against libxml2 — so the empty stub above stops
being enough and sixteen `xml*` symbols go undefined.

[vcpkg](https://vcpkg.io) builds the one that is needed:

```powershell
git clone https://github.com/microsoft/vcpkg C:\vcpkg
C:\vcpkg\bootstrap-vcpkg.bat
C:\vcpkg\vcpkg.exe install libxml2:x64-windows-static
# -> C:\vcpkg\installed\x64-windows-static\lib\libxml2.lib
```

The repository's `.cargo/config.toml` points `AXLE_LIBXML2_LIB_DIR` at that
directory. If yours is elsewhere, change it there — a build that cannot find it
fails in `axle_codegen_kernel`'s build script, which names this step, rather
than at the final link.

### 4. Rust Toolchain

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

### Error: `could not open 'libxml2s.lib'`
- Create the zero-member stub as shown in [The `libxml2s.lib` stub](#the-libxml2slib-stub)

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
