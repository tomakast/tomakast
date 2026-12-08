//! The selected tile of a grid, Rows or Columns is drawn [`theme::SELECTED_TILE_SCALE`] times
//! larger. When the selection moves, the tile it reaches grows and the one it leaves shrinks
//! back, each from the size it shows at that moment, over
//! [`theme::SELECTED_TILE_GROW_DURATION`], eased out. Timed by the frames' clock: a frame
//! after the end draws every tile at rest or grown, and asks for no further frame.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use gpui_kit::base::animation::ease_out_cubic;

use crate::theme;

/// `size` grown by `progress` (0 at rest .. 1 grown) of the way to
/// [`theme::SELECTED_TILE_SCALE`].
pub(crate) fn grown_by(size: f32, progress: f32) -> f32 {
    size * (1. + (theme::SELECTED_TILE_SCALE - 1.) * progress)
}

/// Tile `ix` changing size since `start`: from `from` to `to` (0 at rest, 1 grown).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Change {
    ix: usize,
    from: f32,
    to: f32,
    start: Instant,
}

impl Change {
    /// How far grown the tile is at `now`.
    fn at(&self, now: Instant, duration: Duration) -> f32 {
        let t = now.saturating_duration_since(self.start).as_secs_f32() / duration.as_secs_f32();
        self.from + (self.to - self.from) * ease_out_cubic(t.clamp(0., 1.))
    }

    fn done(&self, now: Instant, duration: Duration) -> bool {
        now.saturating_duration_since(self.start) >= duration
    }
}

#[derive(Default)]
struct Inner {
    /// Moves of the selection, `(from, to)`, not drawn yet: they start at the next frame.
    pending: Vec<(usize, usize)>,
    /// The tiles still changing size.
    changes: Vec<Change>,
}

/// The sizes of a selection's tiles, kept by the view's state. The selection's moves are told
/// as they happen ([`Growth::moved`]); each frame asks for the sizes at its time
/// ([`Growth::frame`]), which needs only the shared state.
#[derive(Default)]
pub(crate) struct Growth(RefCell<Inner>);

impl Growth {
    /// The selection moved from tile `from` to tile `to`.
    pub(crate) fn moved(&self, from: usize, to: usize) {
        if from != to {
            self.0.borrow_mut().pending.push((from, to));
        }
    }

    /// The tiles changed under the selection: every tile is drawn at rest or grown at once.
    pub(crate) fn forget(&self) {
        let mut inner = self.0.borrow_mut();
        inner.pending.clear();
        inner.changes.clear();
    }

    /// The sizes at a frame at `now`, the selection at `selected`; `still` (reduced motion):
    /// none changes over time.
    pub(crate) fn frame(&self, selected: usize, now: Instant, still: bool) -> Frame {
        self.frame_for(selected, now, still, theme::SELECTED_TILE_GROW_DURATION)
    }

    fn frame_for(&self, selected: usize, now: Instant, still: bool, duration: Duration) -> Frame {
        let mut inner = self.0.borrow_mut();
        let Inner { pending, changes } = &mut *inner;
        if still {
            pending.clear();
            changes.clear();
        }
        for (from, to) in pending.drain(..) {
            // Each from the size it shows now: before this move `from` was the selected one.
            let shown = |ix: usize| {
                changes
                    .iter()
                    .find(|c| c.ix == ix)
                    .map_or(if ix == from { 1. } else { 0. }, |c| c.at(now, duration))
            };
            let (left, reached) = (shown(from), shown(to));
            // Any other tile still shrinking keeps shrinking.
            changes.retain(|c| c.ix != from && c.ix != to);
            changes.push(Change {
                ix: from,
                from: left,
                to: 0.,
                start: now,
            });
            changes.push(Change {
                ix: to,
                from: reached,
                to: 1.,
                start: now,
            });
        }
        // An ended change leaves its tile where it rests: at rest, or grown if selected.
        changes.retain(|c| !c.done(now, duration));
        Frame {
            selected,
            now,
            duration,
            changes: changes.clone(),
        }
    }
}

/// The tiles' sizes at one frame.
pub(crate) struct Frame {
    selected: usize,
    now: Instant,
    duration: Duration,
    changes: Vec<Change>,
}

impl Frame {
    /// How far grown tile `ix` is: 0 at rest .. 1 grown.
    pub(crate) fn progress(&self, ix: usize) -> f32 {
        self.changes
            .iter()
            .find(|c| c.ix == ix)
            .map_or(if ix == self.selected { 1. } else { 0. }, |c| {
                c.at(self.now, self.duration)
            })
    }

    /// Whether a tile is still changing size: another frame is needed.
    pub(crate) fn animating(&self) -> bool {
        !self.changes.is_empty()
    }

    /// The order tiles are painted in, so that the larger ones lie over their neighbours:
    /// tiles at rest first, then those changing size, then the selected one.
    pub(crate) fn layer(&self, ix: usize) -> u8 {
        if ix == self.selected {
            2
        } else if self.changes.iter().any(|c| c.ix == ix) {
            1
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: Duration = Duration::from_millis(100);

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn a_move_grows_the_reached_tile_and_shrinks_the_left_one() {
        let (g, t0) = (Growth::default(), Instant::now());
        let f = g.frame_for(0, t0, false, D);
        assert_eq!((f.progress(0), f.progress(1)), (1., 0.));
        assert!(!f.animating());

        g.moved(0, 1);
        let f = g.frame_for(1, t0, false, D);
        assert_eq!(
            (f.progress(0), f.progress(1)),
            (1., 0.),
            "they start where they were"
        );
        assert!(f.animating());

        let f = g.frame_for(1, t0 + ms(50), false, D);
        let mid = ease_out_cubic(0.5);
        assert!(near(f.progress(1), mid) && near(f.progress(0), 1. - mid));
        assert_eq!(f.layer(1), 2);
        assert_eq!(f.layer(0), 1);
        assert_eq!(f.layer(2), 0);

        let f = g.frame_for(1, t0 + ms(100), false, D);
        assert_eq!((f.progress(0), f.progress(1)), (0., 1.));
        assert!(!f.animating(), "no frame after the end");
    }

    #[test]
    fn an_interrupted_tile_turns_back_from_where_it_is() {
        let (g, t0) = (Growth::default(), Instant::now());
        g.moved(0, 1);
        g.frame_for(1, t0, false, D);
        // Back to 0 at 20 ms: 0 had shrunk to 1 - e, 1 had grown to e.
        let e = ease_out_cubic(0.2);
        g.moved(1, 0);
        let f = g.frame_for(0, t0 + ms(20), false, D);
        assert!(near(f.progress(0), 1. - e), "{}", f.progress(0));
        assert!(near(f.progress(1), e), "{}", f.progress(1));
        // And on from there, over a full duration.
        let f = g.frame_for(0, t0 + ms(70), false, D);
        let half = ease_out_cubic(0.5);
        assert!(near(f.progress(0), (1. - e) + e * half));
        assert!(near(f.progress(1), e - e * half));
    }

    #[test]
    fn a_third_tile_keeps_shrinking() {
        let (g, t0) = (Growth::default(), Instant::now());
        g.moved(0, 1);
        g.frame_for(1, t0, false, D);
        g.moved(1, 2);
        let f = g.frame_for(2, t0 + ms(20), false, D);
        // 0 is still on its way down, from its own start.
        assert!(near(f.progress(0), 1. - ease_out_cubic(0.2)));
        assert_eq!(f.layer(0), 1);
        let f = g.frame_for(2, t0 + ms(100), false, D);
        assert_eq!(f.progress(0), 0.);
        assert!(f.animating(), "1 and 2 have 20 ms to go");
        let f = g.frame_for(2, t0 + ms(120), false, D);
        assert!(!f.animating());
    }

    #[test]
    fn a_move_long_ago_does_not_play_again() {
        let (g, t0) = (Growth::default(), Instant::now());
        g.moved(0, 1);
        g.frame_for(1, t0, false, D);
        // Back on the screen a while later.
        let f = g.frame_for(1, t0 + ms(5000), false, D);
        assert_eq!((f.progress(0), f.progress(1)), (0., 1.));
        assert!(!f.animating());
    }

    #[test]
    fn reduced_motion_draws_the_end_at_once() {
        let (g, t0) = (Growth::default(), Instant::now());
        g.moved(0, 1);
        let f = g.frame_for(1, t0, true, D);
        assert_eq!((f.progress(0), f.progress(1)), (0., 1.));
        assert!(!f.animating());
    }

    #[test]
    fn forgetting_draws_the_selection_grown() {
        let (g, t0) = (Growth::default(), Instant::now());
        g.moved(0, 1);
        g.frame_for(1, t0, false, D);
        g.forget();
        let f = g.frame_for(1, t0 + ms(10), false, D);
        assert_eq!((f.progress(0), f.progress(1)), (0., 1.));
        assert!(!f.animating());
    }

    #[test]
    fn growth_scales_sizes() {
        assert_eq!(grown_by(100., 0.), 100.);
        assert!(near(grown_by(100., 1.), 100. * theme::SELECTED_TILE_SCALE));
    }
}
