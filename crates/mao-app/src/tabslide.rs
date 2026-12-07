//! Tab bar motion: after a reorder a tab slides from where it was drawn to
//! its new slot instead of jumping there (docs/specs/workspace-layout.md).
//!
//! Only offsets are kept; the layout always holds the final slots, so hit
//! testing never depends on the animation. The app asks for frames only while
//! a slide runs ([`TabSlides::tick`]).

use std::time::{Duration, Instant};

/// How long a slide takes.
pub const SLIDE: Duration = Duration::from_millis(150);
/// Fallback wake-up while sliding (redraws are requested directly too).
pub const STEP: Duration = Duration::from_millis(8);

#[derive(Debug, Clone, Copy)]
struct Slide {
    tab: u64,
    /// Horizontal offset from the slot when the slide started.
    from: f32,
    start: Instant,
}

impl Slide {
    fn offset(&self, now: Instant) -> f32 {
        let t = now.saturating_duration_since(self.start).as_secs_f32() / SLIDE.as_secs_f32();
        self.from * (1.0 - ease_out(t))
    }
}

/// Cubic ease-out: fast start, gentle landing.
fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Tabs on their way to their slots.
#[derive(Debug, Default)]
pub struct TabSlides {
    slides: Vec<Slide>,
}

impl TabSlides {
    /// Tab `tab` moved to a slot `dx` pixels away from where it was: slide it
    /// home. A tab already sliding continues from where it is drawn.
    pub fn start(&mut self, tab: u64, dx: f32, now: Instant) {
        let from = dx + self.offset(tab, now);
        self.place(tab, from, now);
    }

    /// Tab `tab` is drawn exactly `from` pixels from its slot (a dropped tab
    /// under the pointer): slide it home from there.
    pub fn place(&mut self, tab: u64, from: f32, now: Instant) {
        self.slides.retain(|s| s.tab != tab);
        if from.abs() >= 0.5 {
            self.slides.push(Slide {
                tab,
                from,
                start: now,
            });
        }
    }

    /// Where `tab` is drawn relative to its slot.
    pub fn offset(&self, tab: u64, now: Instant) -> f32 {
        self.slides
            .iter()
            .find(|s| s.tab == tab)
            .map_or(0.0, |s| s.offset(now))
    }

    /// Drops finished slides. `true` if a frame is needed: something is still
    /// moving, or a slide just ended and the tab must be drawn in its slot.
    pub fn tick(&mut self, now: Instant) -> bool {
        let any = !self.slides.is_empty();
        self.slides.retain(|s| now < s.start + SLIDE);
        any
    }

    pub fn is_empty(&self) -> bool {
        self.slides.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slides_home_with_ease_out() {
        let t0 = Instant::now();
        let mut s = TabSlides::default();
        s.start(7, 100.0, t0);
        assert_eq!(s.offset(7, t0), 100.0);
        assert_eq!(s.offset(8, t0), 0.0);
        let half = s.offset(7, t0 + SLIDE / 2);
        // Ease-out: past half the way at half the time.
        assert!(half > 0.0 && half < 50.0, "{half}");
        assert_eq!(s.offset(7, t0 + SLIDE), 0.0);
    }

    #[test]
    fn restarting_continues_from_the_drawn_position() {
        let t0 = Instant::now();
        let mut s = TabSlides::default();
        s.start(1, 100.0, t0);
        let mid = t0 + SLIDE / 3;
        let drawn = s.offset(1, mid);
        // The tab is moved one more slot (-100) while still sliding.
        s.start(1, -100.0, mid);
        assert!((s.offset(1, mid) - (drawn - 100.0)).abs() < 1e-3);
        assert_eq!(s.slides.len(), 1);
        // Placed: the drawn position is given, the old slide is forgotten.
        s.place(1, 30.0, mid);
        assert_eq!(s.offset(1, mid), 30.0);
        assert_eq!(s.slides.len(), 1);
    }

    #[test]
    fn tick_asks_one_last_frame_then_stops() {
        let t0 = Instant::now();
        let mut s = TabSlides::default();
        assert!(!s.tick(t0));
        s.start(1, 40.0, t0);
        // Nothing to slide for a tab already home.
        s.start(2, 0.1, t0);
        assert!(s.tick(t0 + SLIDE / 2));
        assert!(!s.is_empty());
        assert!(s.tick(t0 + SLIDE));
        assert!(s.is_empty());
        assert!(!s.tick(t0 + SLIDE * 2));
    }
}
