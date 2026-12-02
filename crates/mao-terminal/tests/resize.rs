//! The grid follows every resize at once; the PTY only gets the size once it
//! has settled (`RESIZE_DEBOUNCE`).

use std::time::{Duration, Instant};

use mao_terminal::{GridSize, Palette, RESIZE_DEBOUNCE, SpawnOptions, Terminal};

fn size(cols: u16) -> GridSize {
    GridSize {
        cols,
        rows: 20,
        cell_width: 8,
        cell_height: 16,
    }
}

#[test]
fn pty_resize_waits_for_the_size_to_settle() {
    let mut term = Terminal::spawn(
        SpawnOptions {
            program: None,
            args: Vec::new(),
            working_directory: None,
            scrollback: 10,
            palette: Palette::new([[0; 3]; 16], [255; 3], [0; 3], [128; 3], [64; 3]),
            integration_dir: None,
        },
        size(80),
        |_| {},
    )
    .expect("spawn");
    assert_eq!(term.resize_due(), None);

    // A drag: every step resizes the grid and pushes the deadline back.
    let start = Instant::now();
    term.resize(size(79));
    let first = term.resize_due().expect("pending after a resize");
    std::thread::sleep(Duration::from_millis(5));
    term.resize(size(78));
    let second = term.resize_due().expect("still pending");
    assert!(second > first, "each step restarts the wait");
    assert_eq!(term.size(), size(78), "the grid follows at once");
    assert!(second >= start + RESIZE_DEBOUNCE);

    // Same size again: nothing new to tell.
    term.resize(size(78));
    assert_eq!(term.resize_due(), Some(second));

    // Too early: still pending. Once due: sent.
    term.flush_resize(second - Duration::from_millis(1));
    assert_eq!(term.resize_due(), Some(second));
    term.flush_resize(second);
    assert_eq!(term.resize_due(), None);
}
