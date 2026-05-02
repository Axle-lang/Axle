# Setup Axle Compiler on Windows

The Axle compiler requires LLVM 18 and Rust toolchain. This guide covers Windows setup.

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

### 2. LLVM 18

Install pre-compiled LLVM 18:

```powershell
# Using Chocolatey
choco install llvm --version=18.1.8

# Or download manually from:
# https://github.com/llvm/llvm-project/releases/download/llvmorg-18.1.8/LLVM-18.1.8-win64.exe
```

After installation, verify LLVM location:
```powershell
$env:LLVM_SYS_181_PREFIX = "C:\Program Files\LLVM"
llvm-config --version
```

### 3. Rust Toolchain

Install Rust stable:

```powershell
# Download from https://rustup.rs/
rustup default stable
rustup update
```

## Configuration

After installing dependencies, configure environment variables:

```powershell
# PowerShell (Permanent)
$env:LLVM_SYS_181_PREFIX = "C:\Program Files\LLVM"
[Environment]::SetEnvironmentVariable("LLVM_SYS_181_PREFIX", "C:\Program Files\LLVM", "User")

# Or modify via GUI:
# Settings → Environment Variables → New User Variable
```

## Building

```bash
# Check LLVM is accessible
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
- Ensure Visual C++ Build Tools are installed (not just Visual Studio installer)
- Verify `VCToolsVersion` is set correctly
- Run: `cargo clean && cargo build` to rebuild

### Error: LLVM not found
- Check `LLVM_SYS_181_PREFIX` environment variable is set
- Ensure LLVM 18 (not 17, 19, etc.) is installed
- Run: `llvm-config --version` to verify

### Error: Linker failure with many undefined symbols
- Update Visual C++ Build Tools to latest version
- Run: `cargo update` to refresh dependency versions
- Try: `rustup update` to get latest Rust

## WSL2 Alternative

If Windows setup is problematic, use WSL2 (Windows Subsystem for Linux):

```bash
# In WSL2 bash
sudo apt-get install -y llvm-18 llvm-18-dev clang-18 build-essential pkg-config
export LLVM_SYS_181_PREFIX=/usr/lib/llvm-18
cargo build --workspace
```

## Notes

- Build times on Windows are generally slower than Linux/macOS
- Release builds take 2-3 minutes
- First build will take longer due to LLVM compilation
- Use `cargo build -p <crate>` to build individual crates quickly
