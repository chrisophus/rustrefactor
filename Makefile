.PHONY: help build check test lint fmt install

.DEFAULT_GOAL := help

BLUE := \033[0;34m
GREEN := \033[0;32m
NC := \033[0m

help: ## Show this help message
	@echo "$(BLUE)rustrefactor Build Targets$(NC)"
	@echo ""
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | sort | awk 'BEGIN {FS = ":.*?## "}; {printf "  $(GREEN)%-20s$(NC) %s\n", $$1, $$2}'

build: ## Build the release binary
	cargo build --release

check: ## fmt check, clippy, tests: the same gate as CI
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings
	cargo test

test: ## Run the test suite
	cargo test

lint: ## cargo clippy with warnings as errors
	cargo clippy --all-targets -- -D warnings

fmt: ## cargo fmt
	cargo fmt

install: ## Install rustrefactor into ~/.cargo/bin
	cargo install --path . --locked
	@echo "$(GREEN)installed rustrefactor at $$(command -v rustrefactor)$(NC)"
	@echo "  verify: rustrefactor --help"
