//! names are demangled before they are interned.

use std::borrow::Cow;

pub(crate) fn candidate(name: &str) -> bool {
    // a mangled name starts with `_ZN` or `_R`, with one underscore
    // more or less. most names are not mangled, and the library
    // searches the whole of each before it looks at its start.
    let start = name.strip_prefix("__").or_else(|| name.strip_prefix('_'));
    let start = start.unwrap_or(name);
    start.starts_with("ZN") || start.starts_with('R')
}

/// A Rust symbol without its hash. Anything else comes back unchanged.
pub(crate) fn demangle(name: &str) -> Cow<'_, str> {
    if !candidate(name) {
        return name.into();
    }
    match rustc_demangle::try_demangle(name) {
        Ok(decoded) => format!("{decoded:#}").into(),
        Err(_) => name.into(),
    }
}

/// As [`demangle`], for a name that may have gone through a demangler of
/// C++ before. That one takes the older Rust mangling apart at its `::`, and
/// leaves the hash and the escapes as they are. No part has a `::`
/// of its own then, so the parts give the mangled name back.
pub(crate) fn demangle_rest(name: &str) -> Cow<'_, str> {
    let hash = name
        .rsplit_once("::")
        .and_then(|(_, h)| h.strip_prefix('h'));
    if !hash.is_some_and(|hash| {
        hash.len() == 16 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }) {
        return demangle(name);
    }
    let mut mangled = String::from("_ZN");
    for part in name.split("::") {
        // a digit would be read as one of the length before it. all else
        // than these is escaped, and is of another language here.
        let written = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'.');
        if part.is_empty() || part.as_bytes()[0].is_ascii_digit() || !part.bytes().all(written) {
            return name.into();
        }
        mangled.push_str(&part.len().to_string());
        mangled.push_str(part);
    }
    mangled.push('E');
    match demangle(&mangled) {
        decoded if decoded == mangled => name.into(),
        decoded => decoded.into_owned().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::{demangle, demangle_rest};

    #[test]
    fn a_half_demangled_name_is_that_of_the_whole_symbol() {
        // what bpftrace 0.25.0 prints, and some of its symbols.
        for (half, symbol, name) in [
            (
                "r::run::hb6b37bfa7be65627",
                "_ZN1r3run17hb6b37bfa7be65627E",
                "r::run",
            ),
            (
                "std::rt::lang_start::_$u7b$$u7b$closure$u7d$$u7d$::h2551f91f4e921944",
                "_ZN3std2rt10lang_start28_$u7b$$u7b$closure$u7d$$u7d$17h2551f91f4e921944E",
                "std::rt::lang_start::{{closure}}",
            ),
            (
                "core::ptr::drop_in_place$LT$alloc..vec..Vec$LT$u8$GT$$GT$::h0123456789abcdef",
                "_ZN4core3ptr46drop_in_place$LT$alloc..vec..Vec$LT$u8$GT$$GT$17h0123456789abcdefE",
                "core::ptr::drop_in_place<alloc::vec::Vec<u8>>",
            ),
        ] {
            assert_eq!(demangle_rest(half), name);
            assert_eq!(demangle_rest(symbol), name);
        }
        for other in [
            "main",
            "foo::bar",
            "foo::h0123",
            "foo::h0123456789ABCDEF",
            "h0123456789abcdef",
            "::h0123456789abcdef",
            "a::1b::h0123456789abcdef",
            "int f<a::b>(c::d)::h0123456789abcdef",
            "operator+(A, int)",
        ] {
            assert_eq!(demangle_rest(other), other);
        }
    }

    #[test]
    fn rust_symbols_lose_their_hash_and_others_stay() {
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
