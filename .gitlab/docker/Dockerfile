# Axle CI image — single base for every GitLab job.
#
# Layered intentionally so a `cargo`-tool reinstall doesn't invalidate
# the LLVM / xwin layers (those are the slow ones).
#
# Built and pushed manually whenever its inputs change:
#     ./.gitlab/docker/build-and-push.sh
#
# Tagging: `:latest` only. Reproducibility comes from pinning every apt
# package, every URL hash, and every cargo install version below.

FROM debian:12-slim

ENV DEBIAN_FRONTEND=noninteractive \
    LANG=C.UTF-8 \
    PATH=/root/.cargo/bin:/usr/local/bin:/usr/bin:/bin

# ── Layer 1: base build tooling + Linux LLVM 21 ─────────────────────
# `llvm-21-dev` provides the headers and static archives `llvm-sys`
# binds to for native Linux builds.
# `lld-21` is shipped to disk so the cross job can use `lld-link` as
# the MSVC-compatible linker without yet another download.
RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential pkg-config ca-certificates curl wget xz-utils \
      make cmake ninja-build \
      gnupg debsigs \
      gettext-base jq \
      libssl-dev zlib1g-dev libxml2-dev \
      libzstd-dev libffi-dev libz3-dev libtinfo-dev libedit-dev \
    && curl -fsSL https://apt.llvm.org/llvm-snapshot.gpg.key \
       | gpg --dearmor > /usr/share/keyrings/llvm.gpg \
    && echo "deb [signed-by=/usr/share/keyrings/llvm.gpg] http://apt.llvm.org/bookworm/ llvm-toolchain-bookworm-21 main" \
       > /etc/apt/sources.list.d/llvm-21.list \
    && apt-get update && apt-get install -y --no-install-recommends \
      llvm-21-dev clang-21 lld-21 libclang-21-dev libpolly-21-dev \
      libstdc++-12-dev \
    && update-alternatives --install /usr/bin/lld-link lld-link /usr/bin/lld-link-21 100 \
    && update-alternatives --install /usr/bin/lld lld /usr/bin/lld-21 100 \
    && update-alternatives --install /usr/bin/clang clang /usr/bin/clang-21 100 \
    # `clang-cl` is the MSVC-compatible front-end. apt.llvm.org packages
    # don't ship `clang-cl-21` as a separate binary; it's the same
    # multicall as clang-21, with argv[0]'s basename selecting the
    # cl.exe-flag-syntax driver. Pointing the alternative at clang-21
    # works because the resulting symlink is invoked as `clang-cl`.
    && update-alternatives --install /usr/bin/clang-cl clang-cl /usr/bin/clang-21 100 \
    # `llvm-lib` and `llvm-ar` ship under `/usr/lib/llvm-21/bin/` only;
    # cargo-xwin calls them by their unversioned name, so expose them on
    # PATH. They're the same multicall binary as `llvm-ar-21`; argv[0]
    # selects the MSVC-lib vs GNU-ar mode at runtime.
    && update-alternatives --install /usr/bin/llvm-lib llvm-lib /usr/lib/llvm-21/bin/llvm-lib 100 \
    && update-alternatives --install /usr/bin/llvm-ar  llvm-ar  /usr/lib/llvm-21/bin/llvm-ar  100 \
    && rm -rf /var/lib/apt/lists/*

ENV LLVM_SYS_211_PREFIX=/usr/lib/llvm-21

# ── Layer 2: Rust stable + nightly (fuzz) + Windows MSVC target ─────
# Stable is the workspace default — bump alongside `rust-toolchain.toml`
# when the MSRV moves. The pin must stay ≥ the MSRV of every cargo
# subcommand baked in layer 3 (`cargo-nextest`, `cargo-llvm-cov`,
# `cargo-deny`, `sccache`). cargo-nextest 0.9.115 raised its MSRV to
# 1.89, so dropping below that here fails the image build with
# "requires rustc 1.89 or newer".
#
# A pinned nightly is co-installed for `cargo-fuzz` (libfuzzer wants
# `-Z sanitizer=address` which only the nightly compiler exposes). The
# pin matches `.gitlab/ci/fuzz.yml`'s `NIGHTLY_TOOLCHAIN` so the image
# and the YAML can't drift — bake-time install means fuzz jobs skip
# the ~60s `rustup toolchain install nightly` on every cold runner.
#
# `--profile minimal` on the nightly side keeps the layer small;
# `--component rust-src` would only be needed for `-Zbuild-std`, which
# we don't use.
# Pinned to the Rust release whose bundled LLVM matches Axle's own LLVM 21
# (1.92.0 → LLVM 21.1.3), so `axle_runtime`'s LTO bitcode is version-compatible
# with the inkwell/lld-21 final link (cross-language LTO of the runtime into
# user code). MUST stay in lock-step with `rust-toolchain.toml`, and only move
# to a release still shipping LLVM 21 — a newer LLVM (rustc ≥ 1.94 → LLVM 22)
# would emit bitcode the LLVM-21 linker cannot read.
ARG RUST_VERSION=1.92.0
ARG NIGHTLY_TOOLCHAIN=nightly-2026-01-15
RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
      | sh -s -- -y --default-toolchain ${RUST_VERSION} --profile minimal \
                  --component rustfmt --component clippy \
                  --component llvm-tools-preview \
    && rustup target add x86_64-unknown-linux-gnu \
    && rustup target add x86_64-pc-windows-msvc \
    && rustup toolchain install --profile minimal "${NIGHTLY_TOOLCHAIN}"

# ── Layer 3: cargo helpers (deb / xwin / nextest) ──────────
# Pin the binary versions so the image is reproducible across rebuilds.
# `cargo-binstall` would be faster but adds a moving dep; one-time
# `cargo install` cost is acceptable for a manually-rebuilt image.
#
# nextest is pre-baked here so the test:unit job doesn't spend ~60s on a
# cold `cargo install` per pipeline run. The YAML still falls back to
# `command -v ... || cargo install` so the pipeline keeps working
# between an upstream change and the next manual image rebuild.
RUN cargo install --locked cargo-deb@2.7.0 \
    && cargo install --locked cargo-xwin@0.18.0 \
    && cargo install --locked --version 0.6.5 xwin \
    && cargo install --locked cargo-nextest@0.9.115 \
    # Source-based coverage via the rustc profiler runtime +
    # `llvm-profdata` / `llvm-cov` from the `llvm-tools-preview`
    # component installed in layer 2. cargo-llvm-cov drives both
    # tools and emits cobertura.xml / lcov.info for GitLab's MR
    # coverage visualisation. Pinned so an upstream breaking
    # change can't surprise the pipeline between rebuilds.
    && cargo install --locked cargo-llvm-cov@0.6.13 \
    # Dependency-hygiene checker (advisories / licenses / bans /
    # sources). Pin matches `.gitlab/ci/test.yml`'s `test:deny`
    # bake-fallback so an out-of-date image still works via the
    # `command -v cargo-deny || cargo install` path.
    && cargo install --locked --version 0.19.4 cargo-deny \
    # libFuzzer driver (cargo subcommand). Used by `.gitlab/ci/fuzz.yml`
    # — baking it shaves ~60s off every fuzz job that hits a cold
    # cache. The crate must be installed against the nightly
    # toolchain that runs it; `+nightly` invokes the variant pinned
    # in layer 2.
    && cargo "+${NIGHTLY_TOOLCHAIN}" install --locked --version 0.12.0 cargo-fuzz \
    # `sccache` — content-addressed object-file cache shared across
    # the test stage's parallel jobs. Sccache hits when `rustc`
    # re-compiles the same crate+flags pair, regardless of which
    # cargo invocation triggered it; combined with the pipeline-
    # wide `RUSTC_WRAPPER=sccache` env (set in `.gitlab-ci.yml`)
    # this lets `test:clippy` and `test:unit` run in parallel
    # without each rebuilding the workspace from scratch.
    && cargo install --locked --version 0.8.2 sccache

# ── Layer 4: Windows LLVM 21 static libs (cross-compile target) ─────
# llvm-sys 211 needs the LLVM static archives built for the *target*
# (x86_64-pc-windows-msvc). The official LLVM project releases ship a
# Windows tarball with bin/include/lib; we extract its `lib/` and
# `include/` for cross-compile use, plus a shim `llvm-config` that
# llvm-sys can run on Linux to discover paths (the bundled
# `llvm-config.exe` won't execute on Linux).
ARG LLVM_WIN_VERSION=21.1.8
RUN mkdir -p /opt/llvm-windows && cd /tmp \
    && curl -fsSL -o llvm-win.tar.xz \
       "https://github.com/llvm/llvm-project/releases/download/llvmorg-${LLVM_WIN_VERSION}/clang+llvm-${LLVM_WIN_VERSION}-x86_64-pc-windows-msvc.tar.xz" \
    && tar -xJf llvm-win.tar.xz \
    && mv "clang+llvm-${LLVM_WIN_VERSION}-x86_64-pc-windows-msvc"/* /opt/llvm-windows/ \
    && rm -rf llvm-win.tar.xz "clang+llvm-${LLVM_WIN_VERSION}-x86_64-pc-windows-msvc" \
    # llvm-sys forwards `cargo:rustc-link-lib=ffi` for the LLVM JIT /
    # Interpreter components. Our codegen never executes anything in
    # process, so /OPT:REF,ICF in the lld-link chain dead-strips those
    # bodies — but the linker still requires `ffi.lib` to *exist* on
    # the search path before it can prove nothing's reachable. Drop in
    # a zero-member ar archive: 8 magic bytes, no symbols, lld accepts
    # it and emits no warning.
    && printf '!<arch>\n' > /opt/llvm-windows/lib/ffi.lib \
    # LLVM 21 (unlike 18) is built with libxml2, so its
    # `llvm-config --system-libs` reports `libxml2s.lib` — which the
    # official Windows release tarball does not bundle. Same treatment as
    # `ffi.lib`: a zero-member ar archive satisfies the linker's
    # search-path existence check, and /OPT:REF,ICF dead-strips the
    # never-actually-referenced symbols so nothing links against it.
    && printf '!<arch>\n' > /opt/llvm-windows/lib/libxml2s.lib

COPY llvm-config-windows-shim.sh /opt/llvm-windows/bin/llvm-config
# llvm-sys probes `$LLVM_SYS_211_PREFIX/bin/llvm-config<EXE_SUFFIX>`,
# and when the *target* is x86_64-pc-windows-msvc EXE_SUFFIX resolves
# to `.exe` — so it tries to run the bundled Windows `llvm-config.exe`,
# which a Linux runner can't execute. Overwrite that with a symlink to
# our shell shim so both names dispatch to the same script.
RUN chmod +x /opt/llvm-windows/bin/llvm-config \
    && ln -sf llvm-config /opt/llvm-windows/bin/llvm-config.exe

# ── Layer 5: xwin cache (MSVC CRT + Windows SDK) ────────────────────
# Pre-fetch so the cross-compile job doesn't spend ~2 minutes
# downloading on every pipeline run. `--accept-license` acknowledges
# Microsoft's redistribution terms for the SDK headers/libs.
ENV XWIN_CACHE_DIR=/opt/xwin-cache
RUN xwin --accept-license --cache-dir /opt/xwin-cache splat --output /opt/xwin

# ── Layer 6: msitools for .msi build on Linux ───────────────────────
# `wixl` (GNOME) parses WiX v3 .wxs and produces a Windows-compatible
# .msi without requiring a Windows host. `msiinfo` lets the package
# job spot-check what landed in the produced .msi.
RUN apt-get update && apt-get install -y --no-install-recommends \
      msitools wixl \
    && rm -rf /var/lib/apt/lists/*

# ── Layer 7: git from source ────────────────────────────────────────
# Bookworm's stock `git` is 2.39, which GitHub's remote refuses. The
# base image cannot move to a suite packaging a newer one: this image
# also *builds* the released Linux binary, which links against its
# glibc, so a newer base raises the floor above what the shipped `.deb`
# promises (`libc6 (>= 2.34)`, `axle_cli/Cargo.toml`) and the compiler
# stops loading on the Debian 12 the install docs point users at.
# Building git in place leaves that floor exactly where it is.
#
# It sits after the Rust layer because it needs it: git links a
# `gitcore` staticlib that cargo builds, and the Makefile's `NO_RUST`
# escape hatch is documented as going away in Git 3.0. That crate
# declares no dependencies and an MSRV of 1.49, so layer 3's toolchain
# builds it without touching the network, and this layer puts no
# constraint on which Rust that layer pins.
#
# Being last also means a git bump rebuilds only itself, where the same
# bump at the top would re-run rustup, every `cargo install` and the
# xwin splat.
#
# The apt package is deliberately not installed: `/usr/local/bin`
# precedes `/usr/bin` on PATH, so a second git would be resolved by
# ordering alone, and which one a job got would depend on whether the
# runner kept that PATH. One git in the image, or none.
#
# `NO_GETTEXT` drops the translation catalogues — CI reads English.
# `NO_TCLTK` drops `gitk` / `git-gui`, which have no display to open.
# Both flags are passed to `all` and `install` in one `make`: git
# records them in GIT-BUILD-OPTIONS, and a second invocation carrying a
# different set rebuilds what the first just produced.
ARG GIT_VERSION=2.55.0
ARG GIT_SHA256=457fdb04dc8728e007d4688695e6912e6f680727920f2a40bf11eacc17505357
RUN apt-get update && apt-get install -y --no-install-recommends \
      libcurl4-openssl-dev libexpat1-dev libpcre2-dev \
    && cd /tmp \
    && curl -fsSL -o git.tar.xz \
       "https://mirrors.edge.kernel.org/pub/software/scm/git/git-${GIT_VERSION}.tar.xz" \
    && echo "${GIT_SHA256}  git.tar.xz" | sha256sum -c - \
    && tar -xJf git.tar.xz \
    && make -C "git-${GIT_VERSION}" -j"$(nproc)" \
         prefix=/usr/local NO_TCLTK=1 NO_GETTEXT=1 USE_LIBPCRE2=1 \
         all install \
    && rm -rf git.tar.xz "git-${GIT_VERSION}" \
    && rm -rf /var/lib/apt/lists/*

# ── Sanity: print the toolchain versions at image build time ────────
# Debian's `llvm-21-dev` ships the versioned `llvm-config-21` on PATH;
# the unversioned `llvm-config` lives under `$LLVM_SYS_211_PREFIX/bin/`
# (the path llvm-sys resolves at build time). Test both so a regression
# in either symlink layout fails fast at image build time.
RUN rustc --version && cargo --version \
    && llvm-config-21 --version \
    && "$LLVM_SYS_211_PREFIX/bin/llvm-config" --version \
    && /opt/llvm-windows/bin/llvm-config --version \
    && cargo deb --version \
    && cargo xwin --version \
    && cargo nextest --version \
    && cargo llvm-cov --version \
    && cargo deny --version \
    && cargo "+${NIGHTLY_TOOLCHAIN}" fuzz --version \
    && sccache --version \
    && git --version \
    && wixl --version

WORKDIR /work
