//! SYM-5: names are demangled before they are interned.

use std::borrow::Cow;

/// A Rust symbol without its hash. Anything else comes back unchanged.
pub(crate) fn demangle(name: &str) -> Cow<'_, str> {
    match rustc_demangle::try_demangle(name) {
        Ok(decoded) => format!("{decoded:#}").into(),
        Err(_) => name.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::demangle;

    #[test]
    fn sym_5_rust_symbols_lose_their_hash_and_others_stay() {
        assert_eq!(demangle("_ZN3foo3bar17h0123456789abcdefE"), "foo::bar");
        assert_eq!(demangle("_RNvCs1234_3foo3bar"), "foo::bar");
        for plain in [
            "main",
            "foo::bar",
            "-[NSView drawRect:]",
            "_ZN",
            "",
            "runtime.mallocgc",
        ] {
            assert_eq!(demangle(plain), plain);
        }
    }
}
