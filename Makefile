.PHONY: check test

check:
	cargo fmt --all --check
	cargo clippy --locked --workspace --all-features --all-targets -- -D warnings
	RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --all-features --no-deps
	$(MAKE) test

test:
	cargo test --locked --workspace --all-features
