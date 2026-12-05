#!/bin/bash
# Shim that emulates `llvm-config.exe` for `llvm-sys` during cross-
# compilation from Linux to x86_64-pc-windows-msvc.
#
# Why a shim instead of the real `llvm-config.exe`:
# - the official LLVM 21.1.8 Windows archive ships only the .exe, which
#   doesn't run on a Linux CI host.
#
# Why target-aware:
# - llvm-sys's build script also runs for HOST builds during a cross
#   compile (any workspace member whose build.rs transitively pulls
#   llvm-sys gets compiled for the host). Cargo passes `TARGET=$triple`
#   into the build script env. When TARGET is the Linux host, MSVC-
#   format library names confuse the parser; when TARGET is Windows we
#   need MSVC-format names. So this shim dispatches on $TARGET.
#
# - For the Linux host path we delegate to the real Debian
#   `llvm-config-21` so the env it returns matches the system LLVM
#   exactly. For the Windows path we emit the names from the prebuilt
#   Windows archive.
#
# Why scan every argument instead of just `$1`:
# - llvm-sys 210 invokes `llvm-config --link-static --libs core …`
#   (or `--libs --link-static`) — multiple flags in a single call. A
#   `case "$1"` shim would match `--link-static` first, return empty,
#   and the LLVM libs would silently never be linked. lld-link then
#   fails with `undefined symbol: LLVMContextDispose` and friends.

set -euo pipefail

WIN_PREFIX="/opt/llvm-windows"
WIN_VERSION="21.1.8"
WIN_LIB_DIR="${WIN_PREFIX}/lib"
LINUX_LLVM_CONFIG="/usr/bin/llvm-config-21"

# Cargo always sets TARGET for build scripts. Default to "windows" if
# the env is unset (manual invocation, sanity-check at image build).
TARGET="${TARGET:-x86_64-pc-windows-msvc}"

if [[ "$TARGET" != *windows* ]]; then
    # Host (Linux) build path: delegate to the real llvm-config-21.
    exec "$LINUX_LLVM_CONFIG" "$@"
fi

# ── Windows target path: scan all args, emit one line per query. ────

list_llvm_libs_gnu() {
    # GNU-style for `--libs`. Some llvm-sys code paths still consult
    # this flag — keep the format so we don't silently break.
    find "${WIN_LIB_DIR}" -maxdepth 1 -name 'LLVM*.lib' -printf '%f\n' \
        | sed 's/\.lib$//' \
        | awk '{print "-l" $0}'
}

list_llvm_libnames_msvc() {
    # llvm-sys 210 actually uses `--libnames` (not `--libs`) to get
    # the LLVM library set. Its MSVC parser strips the `.lib` suffix
    # and rejects anything else, so emit raw `Foo.lib` filenames.
    find "${WIN_LIB_DIR}" -maxdepth 1 -name 'LLVM*.lib' -printf '%f\n'
}

# Set of system libs LLVM needs on Windows (MSVC-style names).
# Mirrors what `llvm-config.exe --system-libs` emits on a real
# Windows toolchain. LLVM 21 is built with libxml2, so it reports
# `libxml2s.lib` (satisfied by the zero-member stub dropped in the
# Dockerfile — never actually referenced, dead-stripped by the linker).
WIN_SYSTEM_LIBS="psapi.lib shell32.lib ole32.lib uuid.lib advapi32.lib ws2_32.lib ntdll.lib libxml2s.lib"

# Listed targets in the prebuilt LLVM 21.1.8 Windows archive. The 21.x
# Windows release builds only these 7 backends (Mips, AMDGPU, Sparc,
# SystemZ, Hexagon, MSP430, XCore, PowerPC, Lanai, LoongArch, AVR, VE
# are absent).
WIN_TARGETS_BUILT="AArch64 ARM BPF NVPTX RISCV WebAssembly X86"

emit_for_arg() {
    case "$1" in
        --version)        echo "$WIN_VERSION" ;;
        --prefix)         echo "$WIN_PREFIX" ;;
        --bindir)         echo "$WIN_PREFIX/bin" ;;
        --includedir)     echo "$WIN_PREFIX/include" ;;
        --libdir)         echo "$WIN_LIB_DIR" ;;
        --cppflags)       echo "-I$WIN_PREFIX/include" ;;
        --cflags)         echo "-I$WIN_PREFIX/include" ;;
        --cxxflags)       echo "-I$WIN_PREFIX/include -std=c++17" ;;
        --ldflags)        echo "-L$WIN_LIB_DIR" ;;
        --libs)           list_llvm_libs_gnu | tr '\n' ' '; echo ;;
        --libnames)       list_llvm_libnames_msvc | tr '\n' ' '; echo ;;
        --system-libs)    echo "$WIN_SYSTEM_LIBS" ;;
        --components)     echo "all" ;;
        --has-rtti)       echo "YES" ;;
        --shared-mode)    echo "static" ;;
        --build-mode)     echo "Release" ;;
        --host-target)    echo "x86_64-pc-windows-msvc" ;;
        --targets-built)  echo "$WIN_TARGETS_BUILT" ;;
        --link-static)    : ;;  # presence-only flag, no output
        --link-shared)    : ;;  # ditto
        --*)              : ;;  # unknown long flag — silent success
        *)                : ;;  # bare component name (e.g. "core") — ignore
    esac
}

for arg in "$@"; do
    emit_for_arg "$arg"
done
