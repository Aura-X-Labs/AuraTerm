.PHONY: all help run build build-native preview-macos test test-native test-scripts clean update release

all: help

NATIVE := --locked --manifest-path native/Cargo.toml

# Xcode can expose a stub metal executable without the Metal Toolchain.
ifneq ($(OS),Windows_NT)
ifeq ($(shell uname -s),Darwin)
SHADER_FLAGS = $(shell (xcrun -sdk macosx metal --version && \
                        xcrun -sdk macosx --find metallib) >/dev/null 2>&1 \
                       || echo --features gpui/runtime_shaders)
endif
endif

run:
	cargo run $(NATIVE) --features workflows $(SHADER_FLAGS) -- $(NATIVE_ARGS)

build: build-native

build-native:
	cargo build $(NATIVE) --release --features workflows $(SHADER_FLAGS)

preview-macos:
	cargo build $(NATIVE) --release --features workflows,gpui/runtime_shaders --target-dir native/target
	python3 scripts/native-preview/release.py local-macos native/target/release/auraterm native/target/preview

test: test-native test-scripts
	cargo test --locked --manifest-path crates/session-core/Cargo.toml
	cargo test --locked --manifest-path crates/terminal-model/Cargo.toml

test-native:
	cargo test $(NATIVE) --workspace --all-features $(SHADER_FLAGS)

test-scripts:
	python -m unittest discover -s scripts -p "test_*.py"
	python -m unittest discover -s scripts/gpui-baseline -p "test_*.py"
	python -m unittest discover -s scripts/native-preview -p "test_*.py"

clean:
	cargo clean --manifest-path native/Cargo.toml
	cargo clean --manifest-path crates/session-core/Cargo.toml
	cargo clean --manifest-path crates/terminal-model/Cargo.toml

update:
	cargo update --manifest-path native/Cargo.toml
	cargo update --manifest-path crates/session-core/Cargo.toml
	cargo update --manifest-path crates/terminal-model/Cargo.toml

release:
	python scripts/sync_site.py

help:
	@echo "  run           Start AuraTerm with optional NATIVE_ARGS"
	@echo "  build         Build the optimized GPUI application (alias build-native)"
	@echo "  preview-macos Build a new local Apple silicon preview app in its own directory"
	@echo "  test          Run all Rust and Python tests"
	@echo "  test-native   Test the native application and services"
	@echo "  test-scripts  Test the baseline and packaging scripts"
	@echo "  clean         Remove Cargo build artifacts"
	@echo "  update        Update Rust dependencies within manifest constraints"
	@echo "  release       Sync Changelog.md and STABLE_VERSION to the local site checkout"
