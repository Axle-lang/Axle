#!/bin/bash
# Shim that emulates `llvm-config.exe` for `llvm-sys` when cross-compiling
# from Linux to x86_64-pc-windows-msvc.
#
# `llvm-sys` runs `$LLVM_SYS_180_PREFIX/bin/llvm-config <flag>` to
# discover include / lib paths and the list of libraries to link.
# The official LLVM Windows archive ships only `llvm-config.exe`,
# which doesn't execute on a Linux runner. This script replicates the
# subset of flags `llvm-sys` consumes (see llvm-sys/build.rs).
#
# Pinned to the matching LLVM_WIN_VERSION in the Dockerfile. Bump both
# together.

set -euo pipefail

PREFIX="/opt/llvm-windows"
VERSION="18.1.8"

# llvm-sys parses `--libs` / `--system-libs` looking for `-lFoo` /
# `Foo.lib` tokens. The Windows archive lays everything in lib/*.lib
# with names like `LLVMSupport.lib`, `LLVMCore.lib`, … . Emit them in
# the same form `llvm-config.exe --libs` would on Windows.
LIB_DIR="${PREFIX}/lib"

list_llvm_libs() {
    # Order matters: `LLVM-C.lib` is the umbrella but llvm-sys also
    # walks the individual `LLVM*.lib` files. List them all.
    find "${LIB_DIR}" -maxdepth 1 -name 'LLVM*.lib' -printf '%f\n' \
        | sed 's/^lib//;s/\.lib$//' \
        | awk '{print "-l" $0}'
}

case "$1" in
    --version)
        echo "$VERSION"
        ;;
    --prefix)
        echo "$PREFIX"
        ;;
    --bindir)
        echo "$PREFIX/bin"
        ;;
    --includedir)
        echo "$PREFIX/include"
        ;;
    --libdir)
        echo "$LIB_DIR"
        ;;
    --cppflags)
        echo "-I$PREFIX/include"
        ;;
    --cflags)
        echo "-I$PREFIX/include"
        ;;
    --cxxflags)
        echo "-I$PREFIX/include -std=c++17"
        ;;
    --ldflags)
        echo "-L$LIB_DIR"
        ;;
    --libs)
        list_llvm_libs | tr '\n' ' '
        echo
        ;;
    --system-libs)
        # Windows system libs llvm needs: psapi.lib, shell32.lib, …
        echo "-lpsapi -lshell32 -lole32 -luuid -ladvapi32 -lws2_32 -lntdll"
        ;;
    --components)
        # Listed components — llvm-sys uses this to validate features.
        # Keep aligned with what we ship; add as needed.
        echo "all"
        ;;
    --has-rtti)
        echo "YES"
        ;;
    --shared-mode)
        echo "static"
        ;;
    --link-static)
        # Some llvm-sys versions probe this flag; respond with empty
        # success.
        ;;
    --build-mode)
        echo "Release"
        ;;
    --host-target)
        echo "x86_64-pc-windows-msvc"
        ;;
    --targets-built)
        # Targets the Windows LLVM archive supports (from llvm-project
        # release notes). This is a superset of what we need.
        echo "AArch64 AMDGPU ARM AVR BPF Hexagon Lanai LoongArch Mips MSP430 NVPTX PowerPC RISCV Sparc SystemZ VE WebAssembly X86 XCore"
        ;;
    *)
        # Unknown flag — emit empty string. Failing here would mask
        # real misuses; emitting empty matches `llvm-config`'s lenient
        # behaviour for unsupported flags.
        ;;
esac
