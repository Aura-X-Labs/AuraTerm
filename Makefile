.PHONY: all help run build build-native build-macos test test-native test-scripts clean update release

all: build

run:
	cargo run --locked $(if $(NATIVE_ARGS),-- $(NATIVE_ARGS))

ifeq ($(shell uname -sm),Darwin arm64)
build: build-macos
else
build: build-native
endif

build-native:
	cargo build --locked --release

build-macos: export CARGO_TARGET_DIR ?= target
build-macos: build-native
	python3 scripts/desktop/release.py local-macos "$(CARGO_TARGET_DIR)/release/auraterm" "$(CARGO_TARGET_DIR)/release"

test: test-native test-scripts

test-native:
	cargo test --locked --workspace --all-features

test-scripts:
	python -m unittest discover -s scripts -p "test_*.py"
	python -m unittest discover -s scripts/gpui-baseline -p "test_*.py"
	python -m unittest discover -s scripts/desktop -p "test_*.py"

clean:
	cargo clean

update:
	cargo update

release:
	python scripts/sync_site.py

help:
	@echo "  run           Start AuraTerm with optional NATIVE_ARGS"
	@echo "  build         Build AuraTerm (default, includes AuraTerm.app on Apple silicon)"
	@echo "  build-native  Build the optimized executable only"
	@echo "  build-macos   Build and sign target/release/AuraTerm.app locally"
	@echo "  test          Run all Rust and Python tests"
	@echo "  test-native   Test the Rust workspace with all features"
	@echo "  test-scripts  Test the baseline and packaging scripts"
	@echo "  clean         Remove Cargo build artifacts"
	@echo "  update        Update Rust dependencies within manifest constraints"
	@echo "  release       Sync Changelog.md and STABLE_VERSION to the local site checkout"
