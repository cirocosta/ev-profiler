//! What a viewer shows of one selection, computed off the frame path:
//! the costs, the flame graph of them and what the selection covers.
//!
//! A [`Scope`] is the question, as plain values that a frame can make
//! and compare. A [`Scene`] is the answer. [`scenes`] starts the
//! worker that turns the newest scope into a scene.

use crate::flame::Flame;
use crate::latest::{Job, Latest};
use evp_analysis::{Costs, Coverage, SelectError, Selection};
use evp_model::{Kind, Profile, TrackId, Unit};
use std::ops::Range;
use std::sync::Arc;

/// Which samples a scene is of. Cloning one copies no list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    /// the tracks, which must agree in kind, unit and event.
    pub tracks: Arc<[TrackId]>,
    /// a range of the clock, or all of it.
    pub range: Option<Range<u64>>,
    /// windows of the clock inside the range, such as the occurrences
    /// of a span.
    pub windows: Option<Arc<[Range<u64>]>>,
    /// keep the stacks with a function whose name contains this.
    pub focus: Option<Arc<str>>,
    /// drop the stacks with a function whose name contains this.
    pub ignore: Option<Arc<str>>,
}

impl Scope {
    /// The whole of some tracks.
    pub fn of(tracks: impl Into<Arc<[TrackId]>>) -> Self {
        Self {
            tracks: tracks.into(),
            range: None,
            windows: None,
            focus: None,
            ignore: None,
        }
    }

    /// The selection that this names in `profile`.
    ///
    /// # Errors
    ///
    /// When the tracks do not go together, or the range or the windows
    /// hold nothing of the clock.
    pub fn select<'p>(&self, profile: &'p Profile) -> Result<Selection<'p>, SelectError> {
        let mut selection = Selection::new(profile, &self.tracks, self.range.clone())?;
        if let Some(windows) = &self.windows {
            selection = selection.within(windows)?;
        }
        if let Some(text) = &self.focus {
            selection = selection.focus(|symbol| symbol.name.contains(&**text));
        }
        if let Some(text) = &self.ignore {
            selection = selection.ignore(|symbol| symbol.name.contains(&**text));
        }
        Ok(selection)
    }
}

/// What frames draw of one scope. The default is the scene before the
/// first answer: it holds nothing and is of no scope.
#[derive(Debug, Default)]
pub struct Scene {
    /// the scope that this is the answer to.
    pub scope: Option<Scope>,
    pub costs: Costs,
    pub flame: Flame,
    /// what the tracks recorded of the range and the windows, before
    /// the filter.
    pub coverage: Coverage,
    /// the range that was selected: the scope's, cut to the clock.
    pub range: Range<u64>,
    /// what a weight of the scene is a weight of.
    pub measure: Option<(Kind, Unit)>,
}

/// Computes scenes of one recording.
pub struct Scenes {
    profile: Arc<Profile>,
}

impl Job for Scenes {
    type Request = Scope;
    type Output = Scene;
    type Error = SelectError;

    fn run(
        &mut self,
        scope: &Scope,
        scene: &mut Scene,
        stopped: &dyn Fn() -> bool,
    ) -> Result<bool, SelectError> {
        // a filter is asked of every call path here, which is not
        // stopped part way: 2.4 ms at the limits.
        let selection = scope.select(&self.profile)?;
        if !scene.costs.rebuild_unless(&selection, stopped)
            || !scene.flame.rebuild_unless(&scene.costs, stopped)
        {
            return Ok(false);
        }
        scene.coverage = selection.coverage_with_totals(Some(scene.costs.unfiltered()));
        scene.range = selection.range().clone();
        scene.measure = Some((selection.kind(), selection.unit()));
        scene.scope = Some(scope.clone());
        Ok(true)
    }
}

/// Start a worker for the scenes of `profile`. A viewer asks it for
/// the scope that the user chose and draws [`Latest::current`]; `wake`
/// is what asks the viewer for a frame when a scene is ready.
///
/// # Errors
///
/// When the thread cannot be started.
pub fn scenes(
    profile: Arc<Profile>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> std::io::Result<Latest<Scenes>> {
    Latest::start(Scenes { profile }, wake)
}

#[cfg(test)]
mod tests {
    use super::*;
    use evp_model::{Builder, PathId, SymbolRef, TrackSpec};
    use std::sync::mpsc::{Receiver, channel};

    /// Two threads of points on one clock, and a track of bytes.
    fn recording() -> (Arc<Profile>, [TrackId; 3]) {
        let mut b = Builder::new("test");
        b.clock(0);
        let points = |b: &mut Builder, name: &str| {
            b.track(TrackSpec::new(name, Kind::Points, Unit::Samples))
                .unwrap()
        };
        let (main, worker) = (points(&mut b, "main"), points(&mut b, "worker"));
        let heap = b
            .track(TrackSpec::new("heap", Kind::Aggregate, Unit::Bytes))
            .unwrap();
        for i in 0..400u64 {
            let mut path = PathId::ROOT;
            for name in ["main", ["draw", "layout", "idle"][(i % 3) as usize]] {
                let symbol = b.symbol(SymbolRef::new(name)).unwrap();
                path = b.push(path, symbol).unwrap();
            }
            let leaf = b.symbol(SymbolRef::new(&format!("f{}", i % 7))).unwrap();
            path = b.push(path, leaf).unwrap();
            b.point(if i % 4 == 0 { worker } else { main }, i, 1 + i % 5, path)
                .unwrap();
            b.add(heap, 64, path).unwrap();
        }
        (Arc::new(b.finish().unwrap()), [main, worker, heap])
    }

    fn worker(profile: &Arc<Profile>) -> (Latest<Scenes>, Receiver<()>) {
        let (signal, wakes) = channel();
        let wake = Arc::new(move || signal.send(()).unwrap());
        (scenes(Arc::clone(profile), wake).unwrap(), wakes)
    }

    fn bars(flame: &Flame) -> Vec<crate::flame::Bar> {
        (0..flame.rows())
            .flat_map(|row| flame.row(row).to_vec())
            .collect()
    }

    #[test]
    fn a_scene_is_what_the_selection_of_its_scope_costs() {
        let (profile, [main, worker_track, _]) = recording();
        let (mut latest, wakes) = worker(&profile);
        assert!(latest.current().scope.is_none());
        assert_eq!(latest.current().flame.rows(), 0);
        let scopes = [
            Scope::of([main, worker_track]),
            Scope {
                range: Some(100..250),
                ..Scope::of([main])
            },
            Scope {
                windows: Some([10..20, 300..340, 900..950].into()),
                focus: Some("draw".into()),
                ..Scope::of([main, worker_track])
            },
            Scope {
                // past the end of the clock: cut to it.
                range: Some(350..10_000),
                ignore: Some("f3".into()),
                ..Scope::of([worker_track, main])
            },
        ];
        for scope in scopes {
            latest.ask(scope.clone());
            wakes.recv().unwrap();
            assert!(matches!(latest.update(), Some(Ok(()))));
            assert!(!latest.busy());
            let scene = latest.current();
            let selection = scope.select(&profile).unwrap();
            let costs = Costs::of(&selection);
            assert_eq!(scene.scope.as_ref(), Some(&scope));
            assert_eq!(scene.costs.total(), costs.total());
            assert_eq!(scene.costs.samples(), costs.samples());
            assert_eq!(scene.costs.functions(), costs.functions());
            assert_eq!(bars(&scene.flame), bars(&Flame::of(&costs)));
            assert_eq!(scene.coverage, selection.coverage());
            assert_eq!(&scene.range, selection.range());
            assert_eq!(scene.measure, Some((Kind::Points, Unit::Samples)));
            assert_ne!(scene.costs.total(), 0, "{scope:?}");
        }
    }

    #[test]
    fn a_scope_that_selects_nothing_leaves_the_scene_and_says_why() {
        let (profile, [main, _, heap]) = recording();
        let (mut latest, wakes) = worker(&profile);
        let shown = Scope::of([main]);
        latest.ask(shown.clone());
        wakes.recv().unwrap();
        assert!(matches!(latest.update(), Some(Ok(()))));
        let total = latest.current().costs.total();
        // a drag can leave the clock, and tracks can disagree.
        for (scope, error) in [
            (
                Scope {
                    range: Some(5000..6000),
                    ..Scope::of([main])
                },
                SelectError::Outside { end: 400 },
            ),
            (
                Scope {
                    windows: Some([900..950, 960..970].into()),
                    ..Scope::of([main])
                },
                SelectError::NoWindow,
            ),
            (Scope::of([]), SelectError::NoTracks),
            (
                Scope::of([main, heap]),
                SelectError::Incompatible { first: 0, other: 2 },
            ),
        ] {
            latest.ask(scope);
            wakes.recv().unwrap();
            assert_eq!(latest.update(), Some(Err(error)));
            assert!(!latest.busy());
            assert_eq!(latest.current().scope.as_ref(), Some(&shown));
            assert_eq!(latest.current().costs.total(), total);
        }
        // and the next scope that selects something is shown.
        latest.replace(Scope::of([heap]));
        wakes.recv().unwrap();
        assert!(matches!(latest.update(), Some(Ok(()))));
        assert_eq!(latest.current().costs.total(), 400 * 64);
        assert_eq!(
            latest.current().measure,
            Some((Kind::Aggregate, Unit::Bytes))
        );
    }
}
