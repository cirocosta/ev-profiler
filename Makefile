.PHONY: check test scale check-go-trace check-ebpf

check:
	cargo fmt --all --check
	cargo clippy --locked --workspace --all-features --all-targets -- -D warnings
	RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --all-features --no-deps
	$(MAKE) test

test:
	cargo test --locked --workspace --all-features

# how long large recordings take. budgets are in docs/scale.md.
scale:
	cargo test --locked --release -p evp-import --test scale -- --ignored --nocapture

# the optional Go converter exercises the CLI with real runtime traces.
check-go-trace:
	cargo build --locked -p evp-cli --target-dir target
	go -C tools/go-trace vet ./...
	EV_PROFILER="$(CURDIR)/target/debug/ev-profiler" go -C tools/go-trace test -count=1 -v ./...

# the optional eBPF recorder. only on Linux, and with sudo.
WALL_TARGET ?= target/ebpf-wall
check-ebpf:
	cargo fmt --manifest-path tools/ebpf/wall/Cargo.toml --check
	cargo clippy --locked --manifest-path tools/ebpf/wall/Cargo.toml --all-targets --target-dir $(WALL_TARGET) -- -D warnings
	cargo test --locked --manifest-path tools/ebpf/wall/Cargo.toml --target-dir $(WALL_TARGET)
