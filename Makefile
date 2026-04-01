.PHONY: build test check fmt clippy clean doc help all dev release

# Colors for output
BOLD := \033[1m
GREEN := \033[32m
YELLOW := \033[33m
RESET := \033[0m

help:
	@echo "$(BOLD)Axle Compiler — Common Tasks$(RESET)"
	@echo ""
	@echo "$(GREEN)Build & Test$(RESET)"
	@echo "  make build       Build entire workspace"
	@echo "  make test        Run all tests"
	@echo "  make check       Check without building"
	@echo "  make dev         Build dev version + run tests"
	@echo "  make release     Build optimized release"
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

clean:
	cargo clean
	rm -rf target/
	@echo "$(GREEN)✓ Clean complete$(RESET)"

# CI-like target
ci: check test fmt clippy
	@echo "$(GREEN)✓ CI checks passed$(RESET)"
