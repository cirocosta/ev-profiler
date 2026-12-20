//! SYM-5: names are demangled before they are interned.

use std::borrow::Cow;

/// A Rust symbol without its hash. Anything else comes back unchanged.
#[inline]
pub fn demangle(name: &str) -> Cow<'_, str> {
    // a mangled name starts with `_ZN` or `_R`, with one underscore
    // more or less. most names are not mangled, and the library
    // searches the whole of each before it looks at its start.
    let start = name.strip_prefix("__").or_else(|| name.strip_prefix('_'));
    let start = start.unwrap_or(name);
    if !start.starts_with("ZN") && !start.starts_with('R') {
        return name.into();
    }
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
