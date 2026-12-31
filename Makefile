.PHONY: check test scale check-go-trace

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
