.PHONY: check test scale

check:
	cargo fmt --all --check
	cargo clippy --locked --workspace --all-features --all-targets -- -D warnings
	RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --all-features --no-deps
	$(MAKE) test

test:
	cargo test --locked --workspace --all-features

# how long large recordings take. budgets are in docs/scale.md.
scale:
	cargo test --locked --release -p ev-profile-import --test scale -- --ignored --nocapture
