.PHONY: build test check fmt clippy clean doc help all dev release corpus corpus-sweeps sweep

# Colors for output
BOLD := \033[1m
GREEN := \033[32m
YELLOW := \033[33m
RESET := \033[0m

# Opt-in RAM-backed scratch for the compile-and-run corpus, for hosts
# whose disk is the bottleneck: `AXLE_RAM_SCRATCH=1 make corpus`.
#
# Opt-in, not default, because the shortcut is host-shaped: macOS and
# Windows have no /dev/shm, and a container's default is 64 MB — small
# enough for a wide runner to overrun mid-suite. `tools/scripts/ram_scratch.sh`
# vets the directory (exists, writable, exec-capable, large enough for
# this host's core count) and prints nothing when it is unusable, which
# leaves TMPDIR alone and the corpus on its normal path.
#
# Recursively expanded (`=`), so the probe only runs for the targets that
# use it — and only when the opt-in is set.
RAM_SCRATCH = $(if $(AXLE_RAM_SCRATCH),$(shell sh tools/scripts/ram_scratch.sh))
TMPDIR_ENV = $(if $(RAM_SCRATCH),TMPDIR=$(RAM_SCRATCH),)

help:
	@echo "$(BOLD)Axle Compiler — Common Tasks$(RESET)"
	@echo ""
	@echo "$(GREEN)Build & Test$(RESET)"
	@echo "  make build       Build entire workspace"
	@echo "  make test        Run all tests"
	@echo "  make check       Check without building"
	@echo "  make dev         Build dev version + run tests"
	@echo "  make release     Build optimized release"
	@echo "  make corpus      Run the compile-and-run corpus"
	@echo "                   (AXLE_RAM_SCRATCH=1 keeps its scratch files in RAM)"
	@echo "  make corpus-sweeps  Run the whole-corpus equivalence sweeps (slow)"
	@echo ""
	@echo "$(GREEN)Code Quality$(RESET)"
	@echo "  make fmt         Format code"
	@echo "  make clippy      Lint with Clippy"
	@echo "  make doc         Generate documentation"
	@echo ""
	@echo "$(GREEN)Modules$(RESET)"
	@echo "  make lexer       Build & test lexer"
	@echo "  make parser      Build & test parser"
	@echo "  make sema        Build & test semantic analyzer"
	@echo "  make codegen     Build & test codegen"
	@echo ""
	@echo "$(GREEN)Maintenance$(RESET)"
	@echo "  make clean       Clean build artifacts"
	@echo "  make sweep       Drop the incremental caches, keep the built artifacts"
	@echo "  make help        Show this help message"

all: build test fmt clippy
	@echo "$(GREEN)✓ All checks passed!$(RESET)"

build:
	cargo build --workspace

test:
	cargo test --workspace --verbose

check:
	cargo check --workspace

dev: build test fmt clippy
	@echo "$(GREEN)✓ Dev build complete$(RESET)"

release:
	cargo build --release --workspace

fmt:
	cargo fmt --all

clippy:
	cargo clippy --workspace --all-targets -- -D warnings

doc:
	cargo doc --workspace --no-deps --open

# Individual crate targets
lexer:
	cargo build -p axle_lexer
	cargo test -p axle_lexer

parser:
	cargo build -p axle_parser
	cargo test -p axle_parser

sema:
	cargo build -p axle_sema
	cargo test -p axle_sema

codegen:
	cargo build -p axle_codegen
	cargo test -p axle_codegen

# The anti-double-free tripwire: it compiles every sample AND runs the
# binary, so its scratch traffic is the heaviest of the suite. Set
# `AXLE_RAM_SCRATCH=1` to keep that traffic in RAM where the host allows
# it; plain `make corpus` is the portable path and behaves like the bare
# cargo invocation.
corpus:
	$(TMPDIR_ENV) cargo test -p axle_cli --test integration

# The three sweeps that rebuild the whole corpus at several settings — codegen
# units, optimisation levels, the allocation counter. They are `#[ignore]`d so
# the corpus above stays quick; this is the explicit second half CI runs too.
corpus-sweeps:
	$(TMPDIR_ENV) cargo test -p axle_cli --test integration -- --ignored

clean:
	cargo clean
	rm -rf target/
	@echo "$(GREEN)✓ Clean complete$(RESET)"

# The incremental caches are pure derived state that cargo never
# garbage-collects — they grow without bound across rebuilds. Dropping
# them costs one non-incremental compile and nothing else, so this is the
# cheap reclaim to reach for before `make clean` throws away every
# artifact in the tree.
sweep:
	rm -rf target/debug/incremental target/release/incremental
	@echo "$(GREEN)✓ Incremental caches dropped$(RESET)"

# CI-like target
ci: check test corpus-sweeps fmt clippy
	@echo "$(GREEN)✓ CI checks passed$(RESET)"
