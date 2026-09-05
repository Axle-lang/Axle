# `check_toolchain_llvm_matches` fixtures

The gate holds that the two toolchains and the linked LLVM agree, because a
disagreement breaks nothing a test would notice: the archives keep linking
(they carry native COFF beside the bitcode) and only the cross-language LTO
stops, silently.

| Fixture | Must be | Why |
|---|---|---|
| `bad_undated_nightly` | **rejected** | `nightly` with no date moves on its own; the day rustc's LLVM passes the linked major the bitcode becomes unreadable and nothing says so. |
| `bad_llvm_mismatch` | **rejected** | the compiler links LLVM 22 while the toolchains ship 21 — the exact shape that makes the final link refuse the archives' bitcode. |
| `bad_nightly_disagrees` | **rejected** | the CI image bakes one nightly and the build recipe names another — the archives would be built by a toolchain the image does not carry. |
| `good_matched` | **accepted** | a dated nightly and a pin that both carry the linked major. |

`bad_llvm_mismatch` is the case that cannot be caught any other way: both other
signals (build green, corpus green) stay green through it.
