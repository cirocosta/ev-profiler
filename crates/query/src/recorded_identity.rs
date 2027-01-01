//! Compare only recorded identity metadata, never source addresses or local files.
//! Matching basenames are not evidence that two images refer to the same file.
use evp_model::Profile;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordedIdentitySource {
    PprofBuildId,
    InstrumentsUuidArchitecture,
    SampleMachOUuid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecordedIdentityContext<'a> {
    pub source: RecordedIdentitySource,
    pub omitted_before: usize,
    pub omitted_after: usize,
    /// Null when either catalog is incomplete. Bounds are recording-level,
    /// so omitted definitions could make a basename ambiguous.
    pub shared_basenames: Option<SharedBasenames<'a>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SharedBasenames<'a> {
    /// A single unambiguous reported identifier on each side, equal as text.
    /// This is not confirmation of the identity of an executable.
    pub equal_reported_identity: usize,
    /// Shared basenames with different unambiguous reported identities.
    pub different_reported_identity: Vec<&'a str>,
    /// Shared basenames with a missing or conflicting identifier on either side.
    pub unresolved: usize,
}

type Identity<'a> = (&'a str, Option<&'a str>);
type Entry<'a> = (&'a str, Option<Identity<'a>>);
type Entries<'a> = Vec<Entry<'a>>;

fn collect<'a>(rows: impl Iterator<Item = (&'a str, Option<Identity<'a>>)>) -> Entries<'a> {
    let mut entries = Entries::with_capacity(rows.size_hint().1.unwrap_or_default());
    entries.extend(rows.filter(|(module, _)| !module.is_empty()));
    entries.sort_unstable_by_key(|row| row.0);
    // Merge each run of one basename. Missing or conflicting identities are
    // sticky, independent of definition order.
    entries.dedup_by(|current, previous| {
        if current.0 != previous.0 {
            return false;
        }
        if current.1 != previous.1 {
            previous.1 = None;
        }
        true
    });
    entries
}

fn shared<'a>(before: &[Entry<'a>], after: Entries<'a>) -> SharedBasenames<'a> {
    let mut result = SharedBasenames {
        equal_reported_identity: 0,
        different_reported_identity: Vec::new(),
        unresolved: 0,
    };
    let mut prior = 0;
    for (name, a) in after {
        while before.get(prior).is_some_and(|row| row.0 < name) {
            prior += 1;
        }
        if let Some(&(bname, b)) = before.get(prior)
            && bname == name
        {
            match (b, a) {
                (Some(b), Some(a)) if b == a => result.equal_reported_identity += 1,
                (Some(_), Some(_)) => result.different_reported_identity.push(name),
                _ => result.unresolved += 1,
            }
        }
    }
    result
}

fn compare<'a>(
    source: RecordedIdentitySource,
    omitted_before: usize,
    omitted_after: usize,
    before: impl FnOnce() -> Entries<'a>,
    after: impl FnOnce() -> Entries<'a>,
) -> RecordedIdentityContext<'a> {
    RecordedIdentityContext {
        source,
        omitted_before,
        omitted_after,
        shared_basenames: (omitted_before == 0 && omitted_after == 0)
            .then(|| shared(&before(), after())),
    }
}

/// Recorded identifiers have format-specific namespaces. Do not compare a
/// pprof build-ID string to a Mach-O UUID, and do not apply module aliases.
/// This diagnostic describes entire recordings, not selected samples.
pub(crate) fn context<'a>(
    before: &'a Profile,
    after: &'a Profile,
) -> Option<RecordedIdentityContext<'a>> {
    if let (Some(b), Some(a)) = (
        before.pprof().and_then(|p| p.mappings.as_deref()),
        after.pprof().and_then(|p| p.mappings.as_deref()),
    ) {
        let entries = |catalog: &'a evp_model::PprofMappingCatalog| {
            collect(catalog.entries().iter().filter_map(|row| {
                Some((
                    row.module.as_deref()?,
                    row.build_id.as_deref().map(|id| (id, None)),
                ))
            }))
        };
        return Some(compare(
            RecordedIdentitySource::PprofBuildId,
            b.omitted(),
            a.omitted(),
            || entries(b),
            || entries(a),
        ));
    }
    if let (Some(b), Some(a)) = (before.images(), after.images()) {
        if before.format() != after.format() {
            return None;
        }
        if before.format() == "sample" {
            let entries = |catalog: &'a evp_model::ImageCatalog| {
                collect(catalog.entries().iter().map(|row| {
                    (
                        &*row.module,
                        row.mach_o_uuid.as_deref().map(|uuid| (uuid, None)),
                    )
                }))
            };
            return Some(compare(
                RecordedIdentitySource::SampleMachOUuid,
                b.omitted(),
                a.omitted(),
                || entries(b),
                || entries(a),
            ));
        }
        if before.format() != "instruments" {
            return None;
        }
        let entries = |catalog: &'a evp_model::ImageCatalog| {
            collect(catalog.entries().iter().map(|row| {
                // An architecture label is needed for a comparable recorded slice.
                let identity = row
                    .mach_o_uuid
                    .as_deref()
                    .zip(row.architecture.as_deref())
                    .map(|(uuid, arch)| (uuid, Some(arch)));
                (&*row.module, identity)
            }))
        };
        return Some(compare(
            RecordedIdentitySource::InstrumentsUuidArchitecture,
            b.omitted(),
            a.omitted(),
            || entries(b),
            || entries(a),
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_single_known_id_per_shared_basename_is_compared() {
        let before = collect(
            [
                ("equal", Some(("A", None))),
                ("equal", Some(("A", None))),
                ("z", Some(("A", None))),
                ("a", Some(("A", None))),
                ("ambiguous", Some(("A", None))),
                ("ambiguous", Some(("B", None))),
                ("missing", None),
                ("missing", Some(("A", None))),
                ("before_only", Some(("A", None))),
                ("", Some(("A", None))),
            ]
            .into_iter(),
        );
        let after = collect(
            [
                ("equal", Some(("A", None))),
                ("z", Some(("B", None))),
                ("a", Some(("B", None))),
                ("ambiguous", Some(("C", None))),
                ("missing", Some(("B", None))),
                ("after_only", Some(("A", None))),
                ("", Some(("B", None))),
            ]
            .into_iter(),
        );
        let result = shared(&before, after);
        assert_eq!(result.equal_reported_identity, 1);
        assert_eq!(result.different_reported_identity, ["a", "z"]);
        assert_eq!(result.unresolved, 2);
    }

    #[test]
    fn unknown_or_conflicting_duplicate_identity_is_order_independent() {
        let a = Some(("A", None));
        let b = Some(("B", None));
        for ids in [
            [a, b, a],
            [a, a, b],
            [b, a, a],
            [a, None, a],
            [a, a, None],
            [None, a, a],
        ] {
            let before = collect(ids.into_iter().map(|id| ("app", id)));
            let result = shared(&before, collect([("app", a)].into_iter()));
            assert_eq!(result.unresolved, 1);
            assert_eq!(result.equal_reported_identity, 0);
            assert_eq!(result.different_reported_identity, [] as [&str; 0]);
        }
    }

    #[test]
    fn incomplete_catalog_does_not_even_read_rows() {
        for (b, a) in [(1, 0), (0, 1), (1, 1)] {
            let result = compare(
                RecordedIdentitySource::PprofBuildId,
                b,
                a,
                || panic!("not comparable"),
                || panic!("not comparable"),
            );
            assert_eq!(result.shared_basenames, None);
            assert_eq!((result.omitted_before, result.omitted_after), (b, a));
        }
    }
    fn profile(format: &'static str, annotate: impl FnOnce(&mut evp_model::Builder)) -> Profile {
        use evp_model::{Builder, Kind, PathId, SymbolRef, TrackSpec, Unit};
        let mut builder = Builder::new(format);
        annotate(&mut builder);
        let symbol = builder.symbol(SymbolRef::new("work")).unwrap();
        let path = builder.push(PathId::ROOT, symbol).unwrap();
        let track = builder
            .track(TrackSpec::new("cpu", Kind::Aggregate, Unit::Time))
            .unwrap();
        builder.add(track, 1, path).unwrap();
        builder.finish().unwrap()
    }

    #[test]
    fn sample_uuid_context_is_separate_and_advisory() {
        let a = "BAD79F53-22D5-3A4A-93C9-19A4ED747996";
        let b = "6376EAC4-A4EE-3AA2-A09C-00F2B651018B";
        let sample = |uuid| profile("sample", |p| p.recorded_image("app", || (uuid, None)));
        let before = sample(Some(a));
        let same = sample(Some(a));
        let after = sample(Some(b));
        let missing = sample(None);
        let ambiguous = profile("sample", |p| {
            p.recorded_image("app", || (Some(a), None));
            p.recorded_image("app", || (Some(b), None));
        });
        let incomplete = profile("sample", |p| {
            p.recorded_image("app", || (Some(a), None));
            p.omit_recorded_image();
        });
        let native = profile("instruments", |p| {
            p.recorded_image("app", || (Some(a), Some("arm64")));
        });
        let result = context(&before, &after).unwrap();
        assert_eq!(result.source, RecordedIdentitySource::SampleMachOUuid);
        assert_eq!(
            result.shared_basenames.unwrap().different_reported_identity,
            ["app"]
        );
        assert_eq!(
            context(&before, &same)
                .unwrap()
                .shared_basenames
                .unwrap()
                .equal_reported_identity,
            1
        );
        for p in [&missing, &ambiguous] {
            assert_eq!(
                context(&before, p)
                    .unwrap()
                    .shared_basenames
                    .unwrap()
                    .unresolved,
                1
            );
        }
        assert!(
            context(&before, &incomplete)
                .unwrap()
                .shared_basenames
                .is_none()
        );
        assert!(context(&before, &native).is_none());
        assert!(context(&native, &before).is_none());
    }

    #[test]
    fn uuid_architecture_is_not_compared_to_opaque_pprof_id() {
        let uuid = "BAD79F53-22D5-3A4A-93C9-19A4ED747996";
        let macho = |arch| {
            profile("instruments", |b| {
                b.recorded_image("app", || (Some(uuid), arch));
            })
        };
        let a = macho(Some("arm64"));
        let same = macho(Some("arm64"));
        let other_arch = macho(Some("x86_64"));
        let missing_arch = macho(None);
        let pprof = profile("pprof", |b| {
            b.pprof_metadata(None, 0, 0, "", "");
            b.pprof_mappings([(Some("app"), Some(uuid))].into_iter());
        });
        assert!(context(&a, &pprof).is_none());
        assert!(context(&pprof, &a).is_none());
        let results = |b| context(&a, b).unwrap().shared_basenames.unwrap();
        assert_eq!(results(&same).equal_reported_identity, 1);
        assert_eq!(results(&other_arch).different_reported_identity, ["app"]);
        assert_eq!(results(&missing_arch).unresolved, 1);
    }
}
