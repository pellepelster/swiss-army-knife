//! the progress of a backup on the terminal

use crate::core::run::RunEvent;
use rust_i18n::t;
use sak_desktop_shared::encoding::printable;
use std::io::IsTerminal;
use unicode_width::UnicodeWidthChar;

/// the progress of a backup on two lines of the terminal, the numbers and the file restic reads,
/// written over at most once a second; none when stderr is no terminal, e.g. in a log
#[derive(Clone)]
pub(super) struct ProgressLine(
    Option<std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>>>,
);

impl ProgressLine {
    pub(super) fn new() -> ProgressLine {
        ProgressLine(std::io::stderr().is_terminal().then(Default::default))
    }

    pub(super) fn show(&self, event: &RunEvent) {
        let Some(shown) = &self.0 else { return };
        let mut shown = shown.lock().unwrap();
        if shown.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(1)) {
            return;
        }
        // back to the start of the first line, when there is one; \x1b[K clears what was longer
        let back = if shown.is_some() { "\x1b[1A\r" } else { "\r" };
        *shown = Some(std::time::Instant::now());
        let width = terminal_width();
        let file = match event {
            RunEvent::Progress {
                current_file: Some(file),
                ..
            } => left_cut(&printable(file), width),
            _ => String::new(),
        };
        eprint!(
            "{back}{}\x1b[K\n{file}\x1b[K",
            right_cut(&printable(&progress_text(event)), width)
        );
    }

    /// the lines are gone, for what comes after them
    pub(super) fn clear(&self) {
        let Some(shown) = &self.0 else { return };
        if shown.lock().unwrap().take().is_some() {
            eprint!("\r\x1b[K\x1b[1A\r\x1b[K");
        }
    }
}

/// the columns a line has: one less than the terminal, a line that wraps is not written over. The
/// terminal of stderr, where the lines go, also when stdout goes elsewhere
fn terminal_width() -> usize {
    let terminal = terminal_size::terminal_size_of(std::io::stderr()).map(|(width, _)| width.0);
    line_width(terminal, std::env::var("COLUMNS").ok().as_deref())
}

/// of the columns the `terminal` says, else the ones of the shell (`COLUMNS`), else 80
fn line_width(terminal: Option<u16>, shell: Option<&str>) -> usize {
    let known = |columns: &usize| *columns > 0;
    terminal
        .map(usize::from)
        .filter(known)
        .or_else(|| shell?.trim().parse().ok().filter(known))
        .unwrap_or(80)
        .saturating_sub(1)
        .max(1)
}

/// the columns of a text, e.g. 2 of a chinese character and none of an accent of its own. Each part
/// of a joined emoji counts: a terminal may show them one by one, and a line too short does not wrap
fn columns(text: &str) -> usize {
    text.chars().map(char_columns).sum()
}

fn char_columns(c: char) -> usize {
    c.width().unwrap_or(0)
}

/// the characters that have `width` columns together at most
fn fitting(characters: impl Iterator<Item = char>, width: usize) -> Vec<char> {
    let mut used = 0;
    characters
        .take_while(|c| {
            used += char_columns(*c);
            used <= width
        })
        .collect()
}

/// the text in `width` columns, its end cut
fn right_cut(text: &str, width: usize) -> String {
    if columns(text) <= width {
        return text.to_string();
    }
    let kept: String = fitting(text.chars(), width - 1).into_iter().collect();
    format!("{kept}…")
}

/// the path in `width` columns, its start cut: its end tells the file
fn left_cut(path: &str, width: usize) -> String {
    if columns(path) <= width {
        return path.to_string();
    }
    let kept = fitting(path.chars().rev(), width - 1);
    // an accent without its letter would be the one of the …
    let kept: String = kept
        .into_iter()
        .rev()
        .skip_while(|c| char_columns(*c) == 0)
        .collect();
    format!("…{kept}")
}

/// how far a backup is: the files and bytes, how fast restic reads them, and the time left
fn progress_text(event: &RunEvent) -> String {
    let RunEvent::Progress {
        percent,
        files_done,
        total_files,
        bytes_done,
        total_bytes,
        bytes_per_second,
        seconds_remaining,
        ..
    } = event
    else {
        return String::new();
    };
    let mut parts = vec![
        t!(
            "cli.progress",
            percent = (percent * 100.0).round() as u64,
            files = files_done,
            total = total_files,
            done = size(*bytes_done),
            size = size(*total_bytes)
        )
        .to_string(),
    ];
    if let Some(rate) = bytes_per_second {
        parts.push(t!("common.progress.rate", rate = size(*rate)).to_string());
    }
    if let Some(seconds) = seconds_remaining.filter(|_| *percent < 1.0) {
        parts.push(t!("common.progress.left", left = duration(seconds)).to_string());
    }
    parts.join(" · ")
}

/// bytes in the largest unit below 1024, as the window shows them
pub(super) fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// a time left, in its largest units
fn duration(seconds: u64) -> String {
    if seconds < 60 {
        return t!("common.duration.seconds", seconds = seconds).to_string();
    }
    let minutes = (seconds + 30) / 60;
    if minutes < 60 {
        return t!("common.duration.minutes", minutes = minutes).to_string();
    }
    t!(
        "common.duration.hours",
        hours = minutes / 60,
        minutes = minutes % 60
    )
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_narrower_than_the_terminal_then_the_shell_then_80_columns() {
        assert_eq!(line_width(Some(120), Some("60")), 119);
        // narrow ones count too
        assert_eq!(line_width(Some(12), None), 11);
        assert_eq!(line_width(Some(1), None), 1);
        // a terminal that does not know it says 0
        assert_eq!(line_width(Some(0), Some(" 60 ")), 59);
        assert_eq!(line_width(None, Some("60")), 59);
        for unknown in [None, Some(""), Some("0"), Some("wide"), Some("-5")] {
            assert_eq!(line_width(None, unknown), 79, "{unknown:?}");
        }
    }

    #[test]
    fn a_cut_line_has_the_columns_at_most_whatever_its_characters() {
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let accents = "e\u{301}".repeat(20);
        for text in [
            "/home/anna/a-long-name.txt",
            "/写真/家族の写真/夏休み.jpg",
            &accents,
        ]
        .into_iter()
        .map(String::from)
        .chain([family.repeat(5)])
        {
            for width in 1..=columns(&text) + 1 {
                for cut in [left_cut(&text, width), right_cut(&text, width)] {
                    assert!(columns(&cut) <= width, "{cut} in {width}");
                    assert_eq!(cut == text, columns(&text) <= width);
                }
            }
        }
        // 2 columns each: one column stays free
        assert_eq!(right_cut("写真写真", 6), "写真…");
        assert_eq!(left_cut("写真写真", 6), "…写真");
        assert_eq!(left_cut("写真写真", 5), "…写真");
        // no accent without its letter
        assert_eq!(left_cut("abe\u{301}d", 2), "…d");
    }

    #[test]
    fn the_progress_line_tells_the_rate_and_the_time_left() {
        let progress = |bytes_per_second, seconds_remaining| RunEvent::Progress {
            percent: 0.25,
            files_done: 3,
            total_files: 12,
            bytes_done: 1536,
            total_bytes: 3 * 1024 * 1024,
            bytes_per_second,
            seconds_remaining,
            current_file: None,
        };
        assert_eq!(
            progress_text(&progress(Some(45 * 1024 * 1024), Some(185))),
            "25% · 3 of 12 files, 1.5 KiB of 3.0 MiB · 45.0 MiB/s processed · about 3 min left"
        );
        // before a second went by, and before restic knows the time left
        assert_eq!(
            progress_text(&progress(None, None)),
            "25% · 3 of 12 files, 1.5 KiB of 3.0 MiB"
        );
        assert_eq!(size(512), "512 B");
        assert_eq!(duration(42), "42 s");
        assert_eq!(duration(2 * 3600 + 5 * 60), "2 h 5 min");
    }

    #[test]
    fn a_line_too_long_for_the_terminal_is_cut() {
        assert_eq!(left_cut("/home/anna/a.txt", 20), "/home/anna/a.txt");
        assert_eq!(left_cut("/home/anna/photos/2026/a.jpg", 12), "…/2026/a.jpg");
        assert_eq!(right_cut("25% · 3 of 12 files", 8), "25% · 3…");
        assert_eq!(right_cut("short", 8), "short");
    }
}
