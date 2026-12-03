//! what `restic backup --json` tells: how far it is, how fast, and its summary

use crate::core::run::{RunEvent, RunSummary};
use serde_json::Value;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// how fast `bytes_done` grows, over the last seconds: steady enough to read, and still the speed of
/// now and not of the whole run
#[derive(Default)]
pub(super) struct Rate(VecDeque<(Instant, u64)>);

impl Rate {
    const WINDOW: Duration = Duration::from_secs(5);

    /// the bytes a second at `now`, with `bytes` done; none before a second of them
    pub(super) fn of(&mut self, now: Instant, bytes: u64) -> Option<u64> {
        self.0.push_back((now, bytes));
        // the oldest kept is the last one at least a window back, so the window is full
        while self.0.len() > 2 && now.duration_since(self.0[1].0) >= Self::WINDOW {
            self.0.pop_front();
        }
        let (since, from) = *self.0.front()?;
        let elapsed = now.duration_since(since).as_secs_f64();
        (elapsed >= 1.0).then(|| (bytes.saturating_sub(from) as f64 / elapsed) as u64)
    }
}

/// when the progress is told: restic says it up to 60 times a second, nobody reads more than one
pub(super) struct Pace {
    every: Duration,
    told: Option<Instant>,
}

impl Pace {
    pub(super) fn once_a_second() -> Self {
        Pace {
            every: Duration::from_secs(1),
            told: None,
        }
    }

    /// the one of a run. A test gets each progress: one that stops a backup while restic reads must
    /// not depend on how fast the computer is
    pub(super) fn of_run() -> Self {
        match cfg!(test) {
            true => Pace {
                every: Duration::ZERO,
                told: None,
            },
            false => Pace::once_a_second(),
        }
    }

    /// whether one is told at `now`: the first one, then one each `every`
    pub(super) fn due(&mut self, now: Instant) -> bool {
        let due = self
            .told
            .is_none_or(|told| now.duration_since(told) >= self.every);
        if due {
            self.told = Some(now);
        }
        due
    }
}

/// what restic said, its first and its last lines: the reason of a failure is one of them, between
/// them can be a line for each file it could not read
#[derive(Default)]
pub(super) struct Said {
    first: Vec<String>,
    last: VecDeque<String>,
}

impl Said {
    /// how many lines are kept at each end
    const LINES: usize = 100;

    pub(super) fn push(&mut self, line: String) {
        if self.first.len() < Self::LINES {
            self.first.push(line);
            return;
        }
        if self.last.len() == Self::LINES {
            self.last.pop_front();
        }
        self.last.push_back(line);
    }

    pub(super) fn text(self) -> String {
        self.first
            .into_iter()
            .chain(self.last)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// the whole percent of the part that is done, from 0 to 1. Rounded down, so nothing shows 100%
/// before the end; a part like 0.29 is not quite 29% as a float
fn whole_percent(done: f64) -> u8 {
    (done * 100.0 + 1e-6).floor().clamp(0.0, 100.0) as u8
}

pub(super) enum Parsed {
    Progress(RunEvent),
    Summary(RunSummary),
}

/// a line of `restic backup --json`: its status or its summary
pub(super) fn parse(line: &str) -> Option<Parsed> {
    let value: Value = serde_json::from_str(line).ok()?;
    let number = |name: &str| value[name].as_u64().unwrap_or(0);
    match value["message_type"].as_str()? {
        "status" => Some(Parsed::Progress(RunEvent::Progress {
            percent: whole_percent(value["percent_done"].as_f64().unwrap_or(0.0)),
            files_done: number("files_done"),
            total_files: number("total_files"),
            bytes_done: number("bytes_done"),
            total_bytes: number("total_bytes"),
            bytes_per_second: None,
            seconds_remaining: value["seconds_remaining"].as_u64(),
            current_file: value["current_files"][0].as_str().map(str::to_string),
        })),
        "summary" => Some(Parsed::Summary(RunSummary {
            files_new: number("files_new"),
            files_changed: number("files_changed"),
            files_unmodified: number("files_unmodified"),
            data_added: number("data_added"),
            empty: number("total_files_processed") == 0,
            snapshot_id: value["snapshot_id"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            ..RunSummary::default()
        })),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_progress_is_told_once_a_second() {
        let start = Instant::now();
        let mut pace = Pace::once_a_second();
        // 60 a second for three seconds
        let told = (0..180u64).filter(|n| pace.due(start + Duration::from_millis(n * 1000 / 60)));
        assert_eq!(told.collect::<Vec<_>>(), [0, 60, 120]);
    }

    #[test]
    fn the_first_and_the_last_lines_are_kept_in_their_order() {
        let said = |lines: usize| {
            let mut said = Said::default();
            (0..lines).for_each(|line| said.push(line.to_string()));
            said.text()
                .lines()
                .map(|line| line.parse().unwrap())
                .collect::<Vec<usize>>()
        };
        assert_eq!(said(0), Vec::<usize>::new());
        for all in [1, 99, 100, 101, 200] {
            assert_eq!(said(all), (0..all).collect::<Vec<_>>());
        }
        assert_eq!(
            said(70_000),
            (0..100).chain(69_900..70_000).collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_rate_is_the_bytes_a_second_over_the_last_seconds() {
        let start = Instant::now();
        let at = |seconds: f64| start + Duration::from_secs_f64(seconds);
        let mut rate = Rate::default();
        // nothing before a second went by
        assert_eq!(rate.of(at(0.0), 0), None);
        assert_eq!(rate.of(at(0.5), 50), None);
        assert_eq!(rate.of(at(1.0), 100), Some(100));
        assert_eq!(rate.of(at(2.0), 300), Some(150));
        // a run that slows down: after the window only the slow seconds count
        for second in 3..=10 {
            rate.of(at(second as f64), 300 + (second - 2) * 10);
        }
        assert_eq!(rate.of(at(11.0), 390), Some(10));
    }

    #[test]
    fn the_percent_is_whole_and_100_only_at_the_end() {
        for (done, percent) in [
            (0.0, 0),
            (0.0099, 0),
            (0.095, 9),
            (0.996, 99),
            (0.999999, 99),
            (1.0, 100),
            (1.2, 100),
            (-1.0, 0),
            (f64::NAN, 0),
        ] {
            assert_eq!(whole_percent(done), percent, "{done}");
        }
        for percent in 0..=100 {
            assert_eq!(whole_percent(f64::from(percent) / 100.0), percent);
        }
    }

    #[test]
    fn the_progress_and_the_summary_of_restic_are_read() {
        let status = r#"{"message_type":"status","percent_done":0.5,"total_files":2,"files_done":1,"total_bytes":300,"bytes_done":150,"seconds_remaining":42,"current_files":["/home/anna/a.txt","/home/anna/b.txt"]}"#;
        match parse(status) {
            Some(Parsed::Progress(RunEvent::Progress {
                percent,
                files_done,
                total_bytes,
                seconds_remaining,
                current_file,
                ..
            })) => {
                assert_eq!(
                    (percent, files_done, total_bytes, seconds_remaining),
                    (50, 1, 300, Some(42))
                );
                assert_eq!(current_file.as_deref(), Some("/home/anna/a.txt"));
            }
            _ => panic!("no progress"),
        }
        let summary = r#"{"message_type":"summary","files_new":2,"files_changed":1,"files_unmodified":4,"total_files_processed":7,"data_added":3003594,"snapshot_id":"f7df"}"#;
        match parse(summary) {
            Some(Parsed::Summary(done)) => assert_eq!(
                done,
                RunSummary {
                    files_new: 2,
                    files_changed: 1,
                    files_unmodified: 4,
                    data_added: 3003594,
                    snapshot_id: "f7df".to_string(),
                    ..RunSummary::default()
                }
            ),
            _ => panic!("no summary"),
        }
        // a snapshot without a file, e.g. of a disk that is not mounted (BK-13)
        let empty = r#"{"message_type":"summary","files_new":0,"total_files_processed":0,"snapshot_id":"a1"}"#;
        assert!(matches!(
            parse(empty),
            Some(Parsed::Summary(RunSummary { empty: true, .. }))
        ));
        assert!(parse("not json").is_none());
        assert!(parse(r#"{"message_type":"verbose_status"}"#).is_none());
    }
}
