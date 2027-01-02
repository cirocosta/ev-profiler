//! Call paths without some of their frames.
// fixtures name a builder, a track, a profile and symbols with one letter.
#![allow(clippy::many_single_char_names)]

use evp_model::{Builder, Kind, PathId, Profile, Shortened, SymbolRef, TrackSpec, Unit};

/// Stacks as `a;b;c`, and the path of each.
fn stacks(lines: &[&str]) -> (Profile, Vec<PathId>) {
    let mut b = Builder::new("test");
    let t = b
        .track(TrackSpec::new("t", Kind::Aggregate, Unit::Count))
        .unwrap();
    let mut paths = Vec::new();
    for line in lines {
        let frames: Vec<_> = line
            .split(';')
            .map(|name| b.symbol(SymbolRef::new(name)).unwrap())
            .collect();
        let path = b.path(&frames).unwrap();
        b.add(t, 1, path).unwrap();
        paths.push(path);
    }
    (b.finish().unwrap(), paths)
}

fn names(short: &Shortened, recorded: PathId) -> String {
    let table = short.table();
    let frames = table.frames(short.path(recorded));
    let names: Vec<&str> = frames.iter().map(|&id| &*table.symbol(id).name).collect();
    names.join(";")
}

#[test]
fn frames_are_left_out_wherever_they_are_on_a_path() {
    let (p, paths) = stacks(&["a;k;b;k;k", "k;a", "a;b", "a", "k", "k;k"]);
    let short = p.without_frames(|symbol| &*symbol.name == "k");
    let left: Vec<_> = paths.iter().map(|&path| names(&short, path)).collect();
    assert_eq!(left, ["a;b", "a", "a;b", "a", "[skipped]", "[skipped]"]);
    // equal stacks are one path, and the depth is that of what is left.
    assert_eq!(short.path(paths[0]), short.path(paths[2]));
    assert_eq!(short.path(paths[4]), short.path(paths[5]));
    assert_eq!(short.table().depth(short.path(paths[0])), 2);
    // the root, `a`, `a;b` and what stands for nothing.
    assert_eq!(short.table().path_count(), 4);
    assert_eq!(short.path(PathId::ROOT), PathId::ROOT);
    assert_eq!(short.functions(), 1);
    assert!(short.skips(p.leaf(paths[4]).unwrap()));
    assert!(!short.skips(p.leaf(paths[3]).unwrap()));
}

#[test]
fn parents_come_before_children_and_recursion_is_found_again() {
    let (p, paths) = stacks(&["k;f;g;f", "f;k;f", "g;k;f"]);
    let short = p.without_frames(|symbol| &*symbol.name == "k");
    let table = short.table();
    for path in table.path_ids() {
        assert!(table.parent(path) < path);
    }
    let outermost = |i: usize| table.frame(short.path(paths[i])).unwrap().outermost;
    assert_eq!([0, 1, 2].map(outermost), [false, false, true]);
    // a stack that keeps a frame needs nothing to stand for it, but the
    // path `k` alone is there as the caller of `f`.
    assert_eq!(
        names(&short, p.parent(p.parent(p.parent(paths[0])))),
        "[skipped]"
    );
}

#[test]
fn a_function_that_is_not_there_changes_nothing() {
    let (p, paths) = stacks(&["a;b", "a;c;a"]);
    let short = p.without_frames(|_| false);
    assert_eq!(short.functions(), 0);
    assert_eq!(short.table().path_count(), p.path_count());
    assert_eq!(short.table().symbols(), p.symbols());
    for path in paths {
        assert_eq!(short.path(path), path);
        assert_eq!(short.table().frame(path), p.frame(path));
    }
}

#[test]
fn source_sites_stay_apart_and_their_functions_are_one_path() {
    let mut b = Builder::new("test");
    let t = b
        .track(TrackSpec::new("t", Kind::Aggregate, Unit::Count))
        .unwrap();
    let [a, k] = ["a", "k"].map(|name| b.symbol(SymbolRef::new(name)).unwrap());
    let mut paths = Vec::new();
    b.sampled_sites();
    for line in [3, 7] {
        let at = b.push_site(PathId::ROOT, a, "a.rs", line).unwrap();
        let path = b.push(at, k).unwrap();
        b.add(t, 1, path).unwrap();
        paths.push(path);
    }
    let alone = b.push(PathId::ROOT, k).unwrap();
    b.add(t, 1, alone).unwrap();
    let p = b.finish().unwrap();
    let short = p.without_frames(|symbol| &*symbol.name == "k");
    let table = short.table();
    let [three, seven] = [0, 1].map(|i| short.path(paths[i]));
    assert_ne!(three, seven);
    assert_eq!(table.logical_path(three), table.logical_path(seven));
    assert_eq!(table.frame_location(three), Some(("a.rs", 3)));
    assert_eq!(table.frame_location(seven), Some(("a.rs", 7)));
    assert_eq!(names(&short, alone), "[skipped]");
    assert_eq!(table.frame_location(short.path(alone)), Some(("", 0)));
}
