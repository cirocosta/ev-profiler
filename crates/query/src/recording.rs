//! What a recording holds: its tracks and what each measured.

use evp_model::{Kind, Profile, Track, TrackId, Unit};
use serde::Serialize;

/// A recording as every answer describes it. `origin_ns` is the tick of
/// the input clock at time 0, as text because it can exceed 64 bits.
/// `duration_ns` is 0 when no track has a clock.
#[derive(Clone, Debug, Serialize)]
pub struct Recording<'a> {
    pub path: &'a str,
    pub format: &'a str,
    pub origin_ns: String,
    pub duration_ns: u64,
    pub functions: usize,
    pub tracks: Vec<TrackRow<'a>>,
    pub preferred: Option<usize>,
    pub notes: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pprof: Option<PprofRow<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_catalog: Option<ImageCatalogRow<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pprof_mappings: Option<PprofMappingsRow<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_period_ns: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ImageCatalogRow<'a> {
    pub entries: Vec<ImageRow<'a>>,
    pub omitted: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct ImageRow<'a> {
    pub module: &'a str,
    pub mach_o_uuid: Option<&'a str>,
    pub architecture: Option<&'a str>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PprofMappingsRow<'a> {
    pub entries: Vec<PprofMappingRow<'a>>,
    pub omitted: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct PprofMappingRow<'a> {
    pub module: Option<&'a str>,
    pub build_id: Option<&'a str>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PprofRow<'a> {
    /// Decimal text preserves signed nanoseconds even in JS consumers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture_time_unix_ns: Option<String>,
    pub capture_duration_ns: Option<u64>,
    pub period: Option<u64>,
    pub period_type: Option<&'a str>,
    pub period_unit: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label_filter: Option<PprofLabelFilterRow<'a>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PprofLabelFilterRow<'a> {
    pub key: &'a str,
    pub value: &'a str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub numeric_unitless: bool,
    pub matched: u64,
    pub labelled: u64,
    pub discarded: u64,
    pub unresolved: u64,
}

impl PprofLabelFilterRow<'_> {
    pub fn type_suffix(&self) -> &'static str {
        if self.numeric_unitless {
            " (unitless numeric)"
        } else {
            ""
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct TrackRow<'a> {
    pub number: usize,
    pub name: &'a str,
    #[serde(serialize_with = "super::ser::kind")]
    pub kind: Kind,
    #[serde(serialize_with = "super::ser::unit")]
    pub unit: Unit,
    pub event: Option<&'a str>,
    pub process: Option<&'a str>,
    pub pid: Option<u64>,
    pub tid: Option<u64>,
    pub samples: usize,
    pub marks: usize,
    pub weight: u64,
    pub extent_ns: Option<[u64; 2]>,
    pub cpu: Option<CpuRow>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct CpuRow {
    pub attributed_ns: u64,
    pub raw_ns: u64,
    pub missing: usize,
}

impl<'a> Recording<'a> {
    pub fn of(profile: &'a Profile, path: &'a str) -> Self {
        let clocked = |track: &Track| track.kind() != Kind::Aggregate;
        Self {
            path,
            format: profile.format(),
            origin_ns: profile.origin().to_string(),
            duration_ns: if profile.tracks().iter().any(clocked) {
                profile.duration()
            } else {
                0
            },
            functions: profile.symbols().len(),
            tracks: profile
                .tracks()
                .iter()
                .enumerate()
                .map(|(i, track)| {
                    let thread = track.thread();
                    let extent = track.extent();
                    TrackRow {
                        number: i + 1,
                        name: track.name(),
                        kind: track.kind(),
                        unit: track.unit(),
                        event: track.event(),
                        process: Some(&*thread.process).filter(|name| !name.is_empty()),
                        pid: thread.pid,
                        tid: thread.tid,
                        samples: track.samples().len(),
                        marks: track.marks().len(),
                        weight: track.total(),
                        extent_ns: clocked(track).then_some([extent.start, extent.end]),
                        cpu: track.cpu().map(|cpu| CpuRow {
                            attributed_ns: cpu.attributed_ns(),
                            raw_ns: cpu.raw_ns,
                            missing: cpu.missing,
                        }),
                    }
                })
                .collect(),
            preferred: profile.preferred().map(TrackId::number),
            notes: profile.notes(),
            pprof: profile.pprof().map(|p| PprofRow {
                capture_time_unix_ns: p.capture_time_unix_ns.map(|n| n.to_string()),
                capture_duration_ns: p.capture_duration_ns,
                period: p.period,
                period_type: p.period_type.as_deref(),
                period_unit: p.period_unit.as_deref(),
                label_filter: p.label_filter.as_ref().map(|filter| PprofLabelFilterRow {
                    key: &filter.key,
                    value: &filter.value,
                    numeric_unitless: filter.numeric_unitless,
                    matched: filter.matched,
                    labelled: filter.labelled,
                    discarded: filter.discarded,
                    unresolved: filter.unresolved,
                }),
            }),
            pprof_mappings: profile
                .pprof()
                .and_then(|metadata| metadata.mappings.as_deref())
                .map(|catalog| PprofMappingsRow {
                    entries: catalog
                        .entries()
                        .iter()
                        .map(|mapping| PprofMappingRow {
                            module: mapping.module.as_deref(),
                            build_id: mapping.build_id.as_deref(),
                        })
                        .collect(),
                    omitted: catalog.omitted(),
                }),
            sample_period_ns: profile.sample_period_ns(),
            image_catalog: profile.images().map(|catalog| ImageCatalogRow {
                entries: catalog
                    .entries()
                    .iter()
                    .map(|image| ImageRow {
                        module: &image.module,
                        mach_o_uuid: image.mach_o_uuid.as_deref(),
                        architecture: image.architecture.as_deref(),
                    })
                    .collect(),
                omitted: catalog.omitted(),
            }),
        }
    }
}
