//! Maō (魔王), the mascot: a pixel-art oni samurai that peeks out of the corner
//! of a pane when a long command finishes, and on a few other occasions
//! (docs/specs/mascot.md).
//!
//! Everything here is pure logic over `Instant`s, so it is tested without a GPU;
//! the app only asks [`Mascot::next_wake`] for a timer while he is shown.

use std::time::{Duration, Instant};

use mao_render::{Align, Rgb8, UiFrame};
use mao_ui::{PaneId, Rect};

use crate::chrome::{Colors, Metrics, text};

pub const W: usize = 36;
pub const H: usize = 38;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    /// Cyan eyes, blinks now and then.
    Idle,
    /// The eyes scan from side to side.
    Thinking,
    /// Green eyes.
    Success,
    /// Red eyes.
    Error,
}

/// Palette-indexed sprite.
/// G/g horn (light/shade) · K outline · D armor · M plate · L lit edge ·
/// C glow · c dim glow · W teeth · `.` transparent.
const SPRITE: [&str; H] = [
    ".....G........................G.....",
    "....GG........................GG....",
    "....GGg......................gGG....",
    "....gGG......................GGg....",
    ".....gGG....................GGg.....",
    "......gGG.....KKKKKKKK.....GGg......",
    ".......gGG.KKKLLLLLLLDKKK.GGg.......",
    "........gGGLLLLMMMMMMMLLLGGg........",
    ".......KKgGLLMMMMMMMMMMMGGgKK.......",
    ".....KKLLMLMMMMMMMMMMMMMMMMDDKK.....",
    "...KKLLMMMMMDDDDDDDDDDDDMMMMMDDKK...",
    "..KLMMMDDDDDMMMMMMMMMMMMDDDDDMDDDK..",
    ".KLMMDDMMMMMMMMMMMMMMMMMMMMMMDDDDDK.",
    "KLMDDMMMLLLLLLLLLLLLLLLLLLLLMMMDDDDK",
    "KLMMLLccccccccccccccccccccccccLLMMLK",
    "KLLcccKKKKKKKKKKKKKKKKKKKKKKKKcccLLK",
    "cc.........KKKKKKKKKKKKKK.........cc",
    "...........KDKKDDDDDDKKDK...........",
    "...........KLDCCKKKKCCDLK...........",
    "...........KLDDcCKKCcDDLK...........",
    "...........KLDDDDKKDDDDLK...........",
    "...........KLKKKKKKKKKKLK...........",
    "...........KLWKWKWWKWKWLK.........GK",
    "...........KLWcCCCCCCcWLK........gWK",
    "...........KLKWKWKKWKWKLK.......gMK.",
    "............KKKKKKKKKKKK.......gWK..",
    "............KKKKKKKKKKKK......gMK...",
    "..........KKKLMMMMMMMMMKKK..CgWK....",
    "......KKKKLLKMMMMCCMMMDKMMKCCC......",
    ".....KLLLLMMKMMMDDDDMMDKDDMMCMK.....",
    ".....KLMMMMMKMMDDDDDDMDKDDDDDMK.....",
    ".....KMMDDDDKMMMMMMMMMDKDDDDDDK.....",
    "......KDDDDKKMMMMMMMMMDKKDDDDK......",
    "......KMMK.KccccccccccccK.KDDK......",
    "......KLLK.KDMMMMMMMMMDDK.KMMK......",
    "......KKKK.KDMMKMMMMKMDDK.KKKK......",
    "..........KDMMMMKMMKMMDDDK..........",
    ".........KKKKKK......KKKKKK.........",
];
const EYE_ROWS: [usize; 2] = [18, 19];

/// Rising from (and sinking behind) the pane's bottom edge.
const SLIDE: Duration = Duration::from_millis(220);
/// Animation step of the eyes (8 fps).
const FRAME: Duration = Duration::from_millis(125);
/// Wakeups during the slides (~60 fps).
const SLIDE_STEP: Duration = Duration::from_millis(16);

/// How long he stays out (slides not included).
pub const HOLD_FINISHED: Duration = Duration::from_secs(5);
pub const HOLD_QUIP: Duration = Duration::from_secs(4);
pub const HOLD_SUMMON: Duration = Duration::from_secs(6);

fn color(c: u8, mood: Mood) -> Option<Rgb8> {
    Some(match c {
        b'K' => [7, 13, 16],
        b'D' => [22, 36, 43],
        b'M' => [36, 65, 75],
        b'L' => [58, 100, 112],
        b'G' => [159, 184, 189],
        b'g' => [95, 122, 128],
        b'W' => [216, 243, 238],
        b'C' | b'c' => {
            let [r, g, b] = match mood {
                Mood::Idle | Mood::Thinking => [63, 224, 197],
                Mood::Success => [120, 255, 140],
                Mood::Error => [255, 59, 92],
            };
            if c == b'c' {
                [r / 2 + 8, g / 2 + 8, b / 2 + 8]
            } else {
                [r, g, b]
            }
        }
        _ => return None,
    })
}

/// Maō out on screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Appearance {
    /// Pane he peeks out of.
    pub pane: PaneId,
    pub mood: Mood,
    /// Speech bubble: a title line and an optional detail line.
    pub lines: Vec<String>,
    started: Instant,
    hold: Duration,
}

impl Appearance {
    fn total(&self) -> Duration {
        SLIDE + self.hold + SLIDE
    }

    /// How far out he is: 0 = hidden behind the edge, 1 = fully out.
    pub fn rise(&self, now: Instant) -> f32 {
        let e = now.saturating_duration_since(self.started);
        let ease = |t: f32| 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
        if e < SLIDE {
            ease(e.as_secs_f32() / SLIDE.as_secs_f32())
        } else if e < SLIDE + self.hold {
            1.0
        } else {
            let out = (e - SLIDE - self.hold).as_secs_f32() / SLIDE.as_secs_f32();
            1.0 - ease(out)
        }
    }

    /// Animation frame (8 per second since he appeared).
    pub fn frame(&self, now: Instant) -> u32 {
        (now.saturating_duration_since(self.started).as_millis() / FRAME.as_millis()) as u32
    }

    fn animated(&self) -> bool {
        matches!(self.mood, Mood::Idle | Mood::Thinking)
    }

    /// Color of sprite pixel (x, y) at animation `frame`, `None` = transparent.
    pub fn pixel(&self, x: usize, y: usize, frame: u32) -> Option<Rgb8> {
        let mut c = SPRITE[y].as_bytes()[x];
        if EYE_ROWS.contains(&y) && (12..=23).contains(&x) && matches!(c, b'C' | b'c') {
            match self.mood {
                // Blink: 2 frames out of 40 (shifted so he doesn't blink on arrival).
                Mood::Idle if (frame + 20) % 40 < 2 => c = b'D',
                // Scan: one eye lit, then the other.
                Mood::Thinking if (x < W / 2) != (frame / 3).is_multiple_of(2) => c = b'D',
                _ => {}
            }
        }
        color(c, self.mood)
    }
}

#[derive(Debug, Default)]
pub struct Mascot {
    pub current: Option<Appearance>,
}

impl Mascot {
    /// Shows him (replacing whatever he was saying).
    pub fn show(
        &mut self,
        pane: PaneId,
        mood: Mood,
        lines: Vec<String>,
        hold: Duration,
        now: Instant,
    ) {
        self.current = Some(Appearance {
            pane,
            mood,
            lines,
            started: now,
            hold,
        });
    }

    pub fn dismiss(&mut self) {
        self.current = None;
    }

    /// Drops him once he has sunk back; true if that happened.
    pub fn update(&mut self, now: Instant) -> bool {
        let gone = self
            .current
            .as_ref()
            .is_some_and(|a| now.saturating_duration_since(a.started) >= a.total());
        if gone {
            self.current = None;
        }
        gone
    }

    /// When the next frame is needed, `None` when hidden (no timer at all).
    pub fn next_wake(&self, now: Instant) -> Option<Instant> {
        let a = self.current.as_ref()?;
        let e = now.saturating_duration_since(a.started);
        let leave = a.started + SLIDE + a.hold;
        let end = a.started + a.total();
        Some(if e < SLIDE || now >= leave {
            (now + SLIDE_STEP).min(end)
        } else if a.animated() {
            let next = a.started + FRAME * (a.frame(now) + 1);
            next.min(leave)
        } else {
            leave
        })
    }
}

/// Where Maō and his bubble go for a pane, and the clipping edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// The whole sprite at its current height (may extend below `clip`).
    pub sprite: Rect,
    /// Side of one sprite pixel.
    pub pixel: f32,
    /// Nothing is drawn at or below this y (the pane's bottom edge).
    pub clip: f32,
    pub bubble: Option<Rect>,
}

impl Placement {
    /// The clickable part (visible sprite + bubble).
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let s = self.sprite;
        let visible = Rect::new(s.x, s.y, s.w, (self.clip - s.y).clamp(0.0, s.h));
        visible.contains(x, y) || self.bubble.is_some_and(|b| b.contains(x, y))
    }
}

/// `area`: the part of the pane he peeks out of (its bottom edge is the clip).
pub fn place(a: &Appearance, area: Rect, m: &Metrics, now: Instant) -> Placement {
    let pixel = m.px(2.0).max(1.0);
    let (w, h) = (W as f32 * pixel, H as f32 * pixel);
    let rise = a.rise(now);
    let x = area.right() - w - m.px(18.0);
    let y = (area.bottom() - h * rise).round();
    let sprite = Rect::new(x, y, w, h);
    let bubble = (rise >= 1.0 && !a.lines.is_empty()).then(|| {
        let chars = a.lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) as f32;
        let pad = m.px(12.0);
        let bw = (chars * m.ui_text * 0.56 + 2.0 * pad).min(m.px(380.0));
        let line = m.px(20.0);
        let bh = a.lines.len() as f32 * line + m.px(14.0);
        // Next to his face, pointing at him.
        Rect::new(x - bw - m.px(6.0), y + h * 0.36 - bh / 2.0, bw, bh)
    });
    Placement {
        sprite,
        pixel,
        clip: area.bottom(),
        bubble,
    }
}

const KEY_MASCOT: u64 = 24 << 48;

/// Draws him (one rect per run of same-colored pixels) and his bubble.
pub fn draw(
    ui: &mut UiFrame,
    a: &Appearance,
    p: &Placement,
    m: &Metrics,
    c: &Colors,
    now: Instant,
) {
    let frame = a.frame(now);
    let px = p.pixel;
    for y in 0..H {
        let top = p.sprite.y + y as f32 * px;
        if top >= p.clip {
            break;
        }
        let height = px.min(p.clip - top);
        let mut x = 0;
        while x < W {
            let Some(color) = a.pixel(x, y, frame) else {
                x += 1;
                continue;
            };
            let start = x;
            while x < W && a.pixel(x, y, frame) == Some(color) {
                x += 1;
            }
            let left = p.sprite.x + start as f32 * px;
            ui.rect(left, top, (x - start) as f32 * px, height, color);
        }
    }
    let Some(b) = p.bubble else {
        return;
    };
    let r = m.px(10.0);
    let border = m.gap;
    ui.rounded_rect(
        b.x - border,
        b.y - border,
        b.w + 2.0 * border,
        b.h + 2.0 * border,
        c.divider,
        r + border,
    );
    ui.rounded_rect(b.x, b.y, b.w, b.h, c.raised, r);
    // Tail towards his face.
    let t = m.px(6.0);
    ui.rect(b.right() - m.gap, b.y + b.h / 2.0 - t / 2.0, t, t, c.raised);
    let line = m.px(20.0);
    let pad = m.px(12.0);
    for (i, l) in a.lines.iter().enumerate() {
        let first = i == 0;
        let color = match (first, a.mood) {
            (true, _) => c.fg,
            (false, Mood::Success) => c.branch,
            (false, Mood::Error) => c.error,
            (false, _) => c.dim,
        };
        let mut t = text(
            KEY_MASCOT | i as u64,
            l.as_str(),
            Rect::new(
                b.x + pad,
                b.y + m.px(7.0) + i as f32 * line,
                b.w - 2.0 * pad,
                line,
            ),
            m.ui_text * if first { 1.0 } else { 0.92 },
            color,
            Align::Left,
        );
        t.bold = first && a.lines.len() > 1;
        ui.texts.push(t);
    }
}

/// "1m 20s", "12s", "1h 05m".
pub fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m {:02}s", s / 60, s % 60),
        _ => format!("{}h {:02}m", s / 3600, (s % 3600) / 60),
    }
}

fn shorten(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

/// What he says when a long command finishes. `tab`: 1-based, when it ran
/// in a tab that is not the active one.
pub fn finished(
    command: Option<&str>,
    code: Option<i32>,
    took: Duration,
    tab: Option<usize>,
) -> (Mood, Vec<String>) {
    let title = command
        .filter(|c| !c.trim().is_empty())
        .map_or_else(|| "Command finished".to_owned(), |c| shorten(c, 40));
    let took = format_duration(took);
    let (mood, mut detail) = match code {
        Some(0) | None => (Mood::Success, format!("✓ done in {took}")),
        Some(code) => (Mood::Error, format!("✗ exit {code} · {took}")),
    };
    if let Some(tab) = tab {
        detail.push_str(&format!(" · tab {tab}"));
    }
    (mood, vec![title, detail])
}

/// A one-liner for a few daring commands.
pub fn quip(command: &str) -> Option<&'static str> {
    let c = command.trim().to_lowercase();
    let words: Vec<&str> = c.split_whitespace().collect();
    let has = |w: &str| words.contains(&w);
    let first = words.first().copied().unwrap_or("");
    if first == "rm"
        && words
            .iter()
            .any(|w| w.starts_with('-') && w.contains('r') && w.contains('f'))
        || first == "remove-item" && has("-recurse") && has("-force")
    {
        Some("A bold cut. I hope you aimed well.")
    } else if first == "git" && has("push") && (has("--force") || has("-f")) {
        Some("Force is the path of the reckless.")
    } else if first == "sudo" {
        Some("Even a samurai asks permission.")
    } else {
        None
    }
}

const GREETINGS: &[&str] = &[
    "Konbanwa. Your shells are in good hands.",
    "The blade is sharp. So is your prompt.",
    "Idle hands compile nothing.",
    "Every bug falls to a patient blade.",
    "I guard this terminal. Carry on.",
    "A clean build is a quiet victory.",
];

/// A greeting for "Summon Maō", picked by `seed`.
pub fn greeting(seed: u64) -> &'static str {
    GREETINGS[(seed % GREETINGS.len() as u64) as usize]
}

/// Plain-ASCII Maō for `mao oni --ascii` (no color, no Unicode).
#[cfg(test)]
const ASCII_ART: &str = r"        (              )
         /)          (\
         \\   .--.   //
          \\.'    './/
       .-'            '-.
    .-'                  '-.
   (________________________)
         |  \_    _/  |
         |   >\  /<   |
         | [VVVVVVVV] |
         | [========] |
         | [^^^^^^^^] |
          \__________/
      [###]|   <>   |[###]
       |#||====~~====||#|
          |    ||    |
          '----''----'
";

/// [`ASCII_ART`] with every line padded to the same width, so the shells can
/// put the speech bubble of `mao oni <message>` right after it.
#[cfg(test)]
fn ascii_art() -> String {
    let width = ASCII_ART.lines().map(str::len).max().unwrap_or(0);
    ASCII_ART.lines().map(|l| format!("{l:width$}\n")).collect()
}

/// Maō as half-block cells with 24-bit color (two sprite rows per text line),
/// for `mao oni`. SGR codes are only emitted when a color changes; every line
/// ends with a reset and is padded with blanks to `W` columns (for the bubble).
#[cfg(test)]
fn ansi_art(mood: Mood) -> String {
    use std::fmt::Write;
    let px = |x: usize, y: usize| SPRITE.get(y).and_then(|r| color(r.as_bytes()[x], mood));
    let sgr = |out: &mut String, fg: Option<Rgb8>, bg: Option<Rgb8>| {
        out.push_str("\x1b[0");
        if let Some([r, g, b]) = fg {
            let _ = write!(out, ";38;2;{r};{g};{b}");
        }
        if let Some([r, g, b]) = bg {
            let _ = write!(out, ";48;2;{r};{g};{b}");
        }
        out.push('m');
    };
    let mut out = String::new();
    for y in (0..H).step_by(2) {
        let last = (0..W)
            .rev()
            .find(|&x| px(x, y).is_some() || px(x, y + 1).is_some());
        let mut cur: (Option<Rgb8>, Option<Rgb8>) = (None, None);
        for x in 0..last.map_or(0, |l| l + 1) {
            let (glyph, want) = match (px(x, y), px(x, y + 1)) {
                (None, None) => (' ', (None, None)),
                (Some(t), None) => ('▀', (Some(t), None)),
                (None, Some(b)) => ('▄', (Some(b), None)),
                (Some(t), Some(b)) if t == b => ('█', (Some(t), None)),
                (Some(t), Some(b)) => ('▀', (Some(t), Some(b))),
            };
            // A blank only needs the background off.
            let differs = if glyph == ' ' {
                cur.1.is_some()
            } else {
                want != cur
            };
            if differs {
                sgr(&mut out, want.0, want.1);
                cur = want;
            }
            out.push(glyph);
        }
        if cur != (None, None) {
            out.push_str("\x1b[0m");
        }
        out.push_str(&" ".repeat(W - last.map_or(0, |l| l + 1)));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `shell-integration/oni.{ans,txt}` (printed by `mao oni`) are generated
    /// from the sprite. Run with `MAO_UPDATE_ART=1` to rewrite them.
    #[test]
    fn oni_art_files_are_up_to_date() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shell-integration");
        for (name, art) in [("oni.ans", ansi_art(Mood::Idle)), ("oni.txt", ascii_art())] {
            let path = dir.join(name);
            if std::env::var_os("MAO_UPDATE_ART").is_some() {
                std::fs::write(&path, &art).unwrap();
            }
            let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
            assert!(
                on_disk == art,
                "{name} is stale: run `MAO_UPDATE_ART=1 cargo test -p mao-app oni_art`"
            );
        }
    }

    #[test]
    fn art_is_compact_and_fixed_width() {
        let art = ansi_art(Mood::Idle);
        assert_eq!(art.lines().count(), H / 2);
        // Visible columns: SGR sequences (`ESC [ … m`) take none.
        let visible = |l: &str| {
            let mut esc = false;
            l.chars()
                .filter(|&c| match c {
                    '\x1b' => {
                        esc = true;
                        false
                    }
                    'm' if esc => {
                        esc = false;
                        false
                    }
                    _ => !esc,
                })
                .count()
        };
        assert!(art.lines().all(|l| visible(l) == W));
        let ascii = ascii_art();
        let width = ascii.lines().next().map_or(0, str::len);
        assert!(width > 0 && ascii.lines().all(|l| l.len() == width));
        assert!(art.len() < 12_000, "{} bytes", art.len());
    }

    fn shown(mood: Mood, hold: Duration) -> (Mascot, Instant) {
        let now = Instant::now();
        let mut m = Mascot::default();
        m.show(1, mood, vec!["hi".into()], hold, now);
        (m, now)
    }

    #[test]
    fn sprite_rows_have_the_right_width() {
        assert!(SPRITE.iter().all(|r| r.len() == W));
    }

    #[test]
    fn rises_holds_and_sinks() {
        let (m, t0) = shown(Mood::Success, HOLD_FINISHED);
        let a = m.current.as_ref().expect("shown");
        assert_eq!(a.rise(t0), 0.0);
        assert!(a.rise(t0 + SLIDE / 2) > 0.5);
        assert_eq!(a.rise(t0 + SLIDE + Duration::from_secs(1)), 1.0);
        assert!(a.rise(t0 + SLIDE + HOLD_FINISHED + SLIDE) <= 0.0);
    }

    #[test]
    fn no_timer_when_hidden_and_few_when_still() {
        let m = Mascot::default();
        assert_eq!(m.next_wake(Instant::now()), None);

        // Success doesn't animate: during the hold, the next wakeup is when he leaves.
        let (mut m, t0) = shown(Mood::Success, HOLD_FINISHED);
        let mid = t0 + SLIDE + Duration::from_secs(1);
        assert_eq!(m.next_wake(mid), Some(t0 + SLIDE + HOLD_FINISHED));
        // Idle blinks: 8 fps.
        let (idle, t1) = shown(Mood::Idle, HOLD_SUMMON);
        let mid = t1 + SLIDE + Duration::from_millis(10);
        let next = idle.next_wake(mid).expect("shown");
        assert!(next - mid <= FRAME);
        // Gone after sinking back.
        let end = t0 + SLIDE + HOLD_FINISHED + SLIDE;
        assert!(m.update(end));
        assert_eq!(m.next_wake(end), None);
    }

    #[test]
    fn eyes_follow_the_mood() {
        let (m, _) = shown(Mood::Error, HOLD_FINISHED);
        let a = m.current.as_ref().expect("shown");
        // (14, 18) is a lit eye pixel.
        assert_eq!(a.pixel(14, 18, 0), Some([255, 59, 92]));
        let (m, _) = shown(Mood::Idle, HOLD_SUMMON);
        let a = m.current.as_ref().expect("shown");
        assert_eq!(a.pixel(14, 18, 0), Some([63, 224, 197]));
        assert_eq!(a.pixel(14, 18, 20), Some([22, 36, 43]), "blinking");
    }

    #[test]
    fn messages() {
        let (mood, lines) = finished(Some("cargo build"), Some(0), Duration::from_secs(80), None);
        assert_eq!(mood, Mood::Success);
        assert_eq!(lines, ["cargo build", "✓ done in 1m 20s"]);
        let (mood, lines) = finished(None, Some(101), Duration::from_secs(12), Some(2));
        assert_eq!(mood, Mood::Error);
        assert_eq!(lines, ["Command finished", "✗ exit 101 · 12s · tab 2"]);
        assert_eq!(format_duration(Duration::from_secs(3720)), "1h 02m");
        assert_eq!(shorten(&"x".repeat(50), 10).chars().count(), 10);
    }

    #[test]
    fn quips() {
        assert!(quip("rm -rf target").is_some());
        assert!(quip("rm -fr target").is_some());
        assert!(quip("Remove-Item .\\target -Recurse -Force").is_some());
        assert!(quip("git push --force origin main").is_some());
        assert!(quip("sudo apt update").is_some());
        assert!(quip("rm file.txt").is_none());
        assert!(quip("git push").is_none());
        assert!(quip("echo rm -rf").is_none());
    }
}
