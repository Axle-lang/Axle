// LLD's library entry point, behind a C signature Rust can call.
//
// `lld::lldMain` is C++: it takes `llvm::ArrayRef` and writes through
// `llvm::raw_ostream`. Neither crosses an `extern "C"` boundary, so this file
// exists to turn them into a pointer, a length and a malloc'd string — and to
// be the only place that knows they were ever C++.
//
// Three properties are load-bearing and none is visible from the Rust side.
//
// `lld::lldMain`, not `unsafeLldMain`. LLD's default on a fatal error is to
// call `exit()`, which inside a compiler would end the process with no
// diagnostic, mid-build, leaving whatever the caller was about to report
// unsaid. The library entry runs the driver under a crash-recovery context
// with `exitEarly = false`, so a fatal error comes back as a return code and a
// `canRunAgain` verdict instead.
//
// Crash recovery is switched on around the call. `lldMain`'s recovery context
// catches nothing while the process-wide switch is off: a fatal error then
// finds no current context and takes the `exit()` the entry point was chosen
// to avoid. The `lld` executable flips the switch in its own `main`; a host
// that links the library has to. It is switched back off on the way out so the
// compiler's own faults keep their default handling.
//
// `catch (...)`. An exception escaping into Rust is undefined behaviour — the
// same hazard CONV-023 names in the other direction, where a Rust panic unwinds
// into C. LLD is built without C++ exceptions and is not supposed to throw; the
// two lines of this file that own a `std::vector` and a `std::string` can, and
// "not supposed to" is exactly the claim a boundary exists to stop relying on.
// The build script compiles this file with `/EHsc` under an MSVC-style
// compiler, which is what makes the handler a C++ boundary rather than a
// warning.
//
// The caller owns the report and frees it through `axle_lld_free_report`. It is
// `malloc`'d rather than handed back as a `std::string` because a `std::string`
// freed on the Rust side is a heap mismatch, and the two heaps are already the
// subject of enough of this project's link line.
//
// The manifest merger at the bottom of this file is LLVM's own
// built-without-libxml2 configuration, supplied here so the compiler links no
// libxml2 at all — see the comment above it.

#include "lld/Common/Driver.h"
#include "llvm/Support/CrashRecoveryContext.h"
#include "llvm/Support/Error.h"
#include "llvm/Support/MemoryBuffer.h"
#include "llvm/Support/raw_ostream.h"
#include "llvm/WindowsManifest/WindowsManifestMerger.h"

#include <cstdlib>
#include <cstring>
#include <memory>
#include <string>
#include <system_error>
#include <vector>

LLD_HAS_DRIVER(coff)

namespace {

/// Copy `text` into a `malloc`'d NUL-terminated buffer, or null when it is
/// empty or the allocation fails. A missing report is not a failure: the return
/// code is what says whether the link succeeded.
char *dup_report(const std::string &text) {
  if (text.empty()) {
    return nullptr;
  }
  char *buf = static_cast<char *>(std::malloc(text.size() + 1));
  if (buf == nullptr) {
    return nullptr;
  }
  std::memcpy(buf, text.data(), text.size());
  buf[text.size()] = '\0';
  return buf;
}

/// Crash recovery, on for as long as this object lives. Scoped so that every
/// way out of the link, a C++ exception included, switches it back off.
struct CrashRecoveryScope {
  CrashRecoveryScope() { llvm::CrashRecoveryContext::Enable(); }
  ~CrashRecoveryScope() { llvm::CrashRecoveryContext::Disable(); }
  CrashRecoveryScope(const CrashRecoveryScope &) = delete;
  CrashRecoveryScope &operator=(const CrashRecoveryScope &) = delete;
};

} // namespace

extern "C" {

/// Link a COFF image. Returns LLD's own code — zero on success.
///
/// `argv[0]` is the program name LLD reports in its diagnostics, exactly as on
/// a command line; the caller supplies it.
///
/// `report_out` receives LLD's diagnostics, or null when it said nothing.
/// `can_run_again` receives zero when LLD declares its state unusable for the
/// rest of the process — the caller must not call again.
int axle_lld_link_coff(int argc, const char *const *argv, char **report_out,
                       int *can_run_again) {
  *report_out = nullptr;
  *can_run_again = 1;
  try {
    std::vector<const char *> args(argv, argv + argc);
    std::string report;
    llvm::raw_string_ostream stderr_os(report);
    const lld::DriverDef drivers[] = {{lld::WinLink, &lld::coff::link}};
    const CrashRecoveryScope recovery;
    const lld::Result result =
        lld::lldMain(args, llvm::nulls(), stderr_os, drivers);
    stderr_os.flush();
    *can_run_again = result.canRunAgain ? 1 : 0;
    *report_out = dup_report(report);
    return result.retCode;
  } catch (...) {
    // Nothing about LLD's state is known after this, so the caller is told it
    // may not run again rather than being left to find out.
    *can_run_again = 0;
    return -1;
  }
}

/// Release a report handed back by `axle_lld_link_coff`.
void axle_lld_free_report(char *report) { std::free(report); }

} // extern "C"

// The Windows manifest merger, as LLVM defines it when built without libxml2.
//
// `lldCOFF` names five symbols of `llvm::windows_manifest` — the machinery
// behind `lld-link /manifestinput`, which merges `.manifest` XML documents. The
// LLVM Windows release implements them against libxml2 and ships no libxml2, so
// linking that implementation would make every build of the compiler find and
// install one. The compiler never asks for a manifest: the `lld-link` command
// line in `axle_codegen::binary::linker::argv` passes no `/manifest` or
// `/manifestinput`. So the merger is defined here the way LLVM's own
// `WindowsManifestMerger.cpp` defines it when libxml2 is off: `isAvailable()`
// answers `false`, which is what LLD reads before it would merge anything, and
// `merge` refuses.
//
// These definitions resolve LLD's references before the linker reaches
// `LLVMWindowsManifest.lib`, so that archive's member — the one naming sixteen
// `xml*` symbols — is never pulled. `merge` answers a plain string error
// rather than a `WindowsManifestError`: that type is defined in the same
// member, and naming it would pull the member back in.
namespace llvm {
namespace windows_manifest {

bool isAvailable() { return false; }

class WindowsManifestMerger::WindowsManifestMergerImpl {};

WindowsManifestMerger::WindowsManifestMerger() = default;

WindowsManifestMerger::~WindowsManifestMerger() = default;

Error WindowsManifestMerger::merge(MemoryBufferRef) {
  return createStringError(
      std::make_error_code(std::errc::not_supported),
      "manifest merging is not linked into the Axle compiler");
}

std::unique_ptr<MemoryBuffer> WindowsManifestMerger::getMergedManifest() {
  return nullptr;
}

} // namespace windows_manifest
} // namespace llvm
