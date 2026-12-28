.PHONY: all help run build build-native preview-macos test test-native test-scripts clean update release

all: help

run:
	cargo run --locked $(if $(NATIVE_ARGS),-- $(NATIVE_ARGS))

build: build-native

build-native:
	cargo build --locked --release

preview-macos:
	cargo build --locked --release --target-dir native/target
	python3 scripts/native-preview/release.py local-macos native/target/release/auraterm native/target/preview

test: test-native test-scripts

test-native:
	cargo test --locked --workspace --all-features

test-scripts:
	python -m unittest discover -s scripts -p "test_*.py"
	python -m unittest discover -s scripts/gpui-baseline -p "test_*.py"
	python -m unittest discover -s scripts/native-preview -p "test_*.py"

clean:
	cargo clean

update:
	cargo update

release:
	python scripts/sync_site.py

help:
	@echo "  run           Start AuraTerm with optional NATIVE_ARGS"
	@echo "  build         Build the optimized GPUI application (alias build-native)"
	@echo "  preview-macos Build a new local Apple silicon preview app in its own directory"
	@echo "  test          Run all Rust and Python tests"
	@echo "  test-native   Test the Rust workspace with all features"
	@echo "  test-scripts  Test the baseline and packaging scripts"
	@echo "  clean         Remove Cargo build artifacts"
	@echo "  update        Update Rust dependencies within manifest constraints"
	@echo "  release       Sync Changelog.md and STABLE_VERSION to the local site checkout"
