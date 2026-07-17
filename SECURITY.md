# Security Policy

Axle is a compiler and runtime that produces and links **native code**. We take security reports seriously — both vulnerabilities in the compiler/runtime themselves and cases where the compiler emits unsound code (a miscompile that breaks the memory-safety guarantees the language promises).

## Supported versions

Axle is pre-1.0 and under active development. Security fixes are applied to the latest `main`; there is no long-term support branch yet.

| Version | Supported |
|---|---|
| latest `main` | ✅ |
| older tags | ❌ |

## Reporting a vulnerability

**Please do not open a public issue for a security vulnerability.**

Report privately to **`<security-contact>`** *(replace with the project's security contact before public release)*. Once the project is on GitHub, prefer opening a [private security advisory](https://docs.github.com/en/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability) so the report and fix can be coordinated in one place.

Please include:

- a description of the issue and its impact;
- a minimal `.axle` (or Rust) reproduction, if you have one;
- the compiler version / commit and your platform + LLVM version.

Miscompiles are in scope: if you can show valid Axle source whose produced binary violates a documented guarantee (a double-free, a use-after-move that compiled, an out-of-bounds access the checker should have rejected), that is a security-relevant defect, not just a bug.

## What to expect

- We will acknowledge your report and begin investigating.
- We will keep you updated on progress toward a fix.
- We will credit you in the release notes when the fix ships, unless you prefer to remain anonymous.

Thank you for helping keep Axle and its users safe.
