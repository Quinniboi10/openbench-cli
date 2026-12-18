//! Session-local observations. Neither index HTML nor workload JSON supplies a
//! time series. Use elapsed monotonic time, including slow or missed refreshes.
use super::{Summary, Test};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::{Duration, Instant},
};

const LIMIT: usize = 120;
// At 10s per poll this is nearly four days of full-resolution data and
// about 3 MiB per busy job. Keep recent readings exact when compacting.
const SESSION_LIMIT: usize = 32_768;
const DATAGEN_HALF_LIFE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub at: Instant,
    pub games: u64,
    pub elo: Option<f64>,
    pub llr: Option<f64>,
    pub tri: [u64; 3],
    pub rate: Option<f64>,
}

#[derive(Default)]
pub(super) struct History {
    pub points: VecDeque<Sample>,
    last_progress: Option<Instant>,
    session: bool,
}

pub(super) fn observe_rows(
    histories: &mut HashMap<u64, History>,
    rows: &[Summary],
    at: Instant,
) -> HashSet<u64> {
    let ids: HashSet<_> = rows.iter().map(|t| t.id).collect();
    histories.retain(|id, _| ids.contains(id));
    for row in rows {
        histories.entry(row.id).or_default().observe_row(row, at);
    }
    ids
}

impl Sample {
    pub fn hourly(&self) -> Option<f64> {
        self.rate.map(|r| r * 3600.)
    }
}

impl History {
    pub fn session() -> Self {
        Self {
            session: true,
            ..Self::default()
        }
    }

    pub fn observe_row(&mut self, row: &Summary, at: Instant) {
        if let Some(games) = row.games {
            self.record(
                at,
                &row.test_mode,
                games,
                row.elo,
                row.llr,
                row.tri.unwrap_or_default(),
            );
        } else {
            self.points.clear();
        }
    }

    pub fn observe_test(&mut self, test: &Test, at: Instant) {
        if test.state() == "Pending" {
            self.points.clear();
        } else {
            let llr = (test.test_mode == "SPRT").then_some(test.currentllr);
            self.record(at, &test.test_mode, test.games, test.elo(), llr, test.tri);
        }
    }

    fn record(
        &mut self,
        at: Instant,
        mode: &str,
        games: u64,
        elo: Option<f64>,
        llr: Option<f64>,
        tri: [u64; 3],
    ) {
        if self.points.back().is_some_and(|last| last.games > games) {
            // A server-side restart invalidates both the rate and the old graph.
            self.points.clear();
        }
        if self.session && self.points.len() == SESSION_LIMIT {
            let mut index = 0;
            self.points.retain(|_| {
                let keep = index >= SESSION_LIMIT / 2 || index % 2 == 0;
                index += 1;
                keep
            });
        } else if !self.session && self.points.len() == LIMIT {
            self.points.pop_front();
        }
        // Average over the most recent 30 seconds, or one polling interval
        // when it is longer. Avoid unstable estimates on immediate key repeats.
        let mut rate = self
            .points
            .iter()
            .rev()
            .take_while(|p| at.duration_since(p.at) <= Duration::from_secs(30))
            .last()
            .or_else(|| self.points.back())
            .and_then(|p| {
                let elapsed = at.duration_since(p.at).as_secs_f64();
                (elapsed >= 0.5).then(|| (games - p.games) as f64 / elapsed)
            });
        if mode == "DATAGEN" {
            rate = self.datagen_rate(at, games, rate);
        }
        self.points.push_back(Sample {
            at,
            games,
            elo,
            llr,
            tri,
            rate,
        });
    }

    fn datagen_rate(&mut self, at: Instant, games: u64, rate: Option<f64>) -> Option<f64> {
        let last = self.points.back();
        if last.is_none_or(|p| p.games != games) {
            self.last_progress = Some(at);
        } else if self
            .last_progress
            .is_some_and(|t| at.duration_since(t) >= DATAGEN_HALF_LIFE * 4)
        {
            // An exponential tail would otherwise give stalled jobs an ever-growing ETA.
            return Some(0.);
        }

        // Workers report in batches. Seed from the first usable rate, then
        // weight readings by elapsed time so manual refreshes don't accelerate the EMA.
        let last = last?;
        let Some(previous) = last.rate else {
            return rate;
        };
        let elapsed = at.duration_since(last.at).as_secs_f64();
        let alpha = 1.0 - (-elapsed / DATAGEN_HALF_LIFE.as_secs_f64()).exp2();
        Some(previous + alpha * (rate.unwrap_or(previous) - previous))
    }

    pub fn rate(&self) -> Option<f64> {
        self.points.back()?.rate
    }

    pub fn hourly(&self) -> Option<f64> {
        self.points.back()?.hourly()
    }

    pub fn previous(&self) -> Option<&Sample> {
        self.points.iter().rev().nth(1)
    }

    pub fn added(&self) -> Option<u64> {
        Some(self.points.back()?.games - self.previous()?.games)
    }

    pub fn eta(&self, remaining: u64) -> Option<u64> {
        let rate = self.rate()?;
        (remaining > 0 && rate > 0.0).then(|| (remaining as f64 / rate).ceil() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolling_rate_uses_real_intervals_and_survives_idle_polls() {
        let mut h = History::default();
        let start = Instant::now();
        let at = |t| start + Duration::from_secs(t);
        h.record(at(0), "SPRT", 8, None, Some(-1.), [0; 3]);
        assert_eq!(h.added(), None);
        assert_eq!(h.eta(10), None);
        h.record(at(4), "SPRT", 16, None, Some(1.), [0; 3]);
        h.record(at(10), "SPRT", 20, None, Some(0.), [0; 3]);
        assert_eq!(h.rate(), Some(1.2));
        assert_eq!(h.eta(10), Some(9));
        assert_eq!(h.added(), Some(4));
        h.record(at(41), "SPRT", 20, None, Some(0.), [0; 3]);
        assert_eq!(h.rate(), Some(0.));
        assert_eq!(h.eta(10), None);
        h.record(at(75), "SPRT", 88, None, Some(0.), [0; 3]);
        assert_eq!(h.rate(), Some(2.));
        assert_eq!(h.eta(0), None);
    }

    #[test]
    fn datagen_decay_depends_on_elapsed_time_and_expires_when_idle() {
        let start = Instant::now();
        let at = |t| start + Duration::from_secs(t);
        for polls in [&[90][..], &[60, 90], &[60, 61, 64, 74, 90]] {
            let mut h = History::default();
            h.record(at(0), "DATAGEN", 0, None, None, [0; 3]);
            assert_eq!(h.hourly(), None);
            h.record(at(30), "DATAGEN", 240, None, None, [0; 3]);
            assert_eq!(h.rate(), Some(8.));
            for &t in polls {
                h.record(at(t), "DATAGEN", 240, None, None, [0; 3]);
            }
            assert!((h.rate().unwrap() - 2.).abs() < 1e-12);
            h.record(at(150), "DATAGEN", 240, None, None, [0; 3]);
            assert_eq!(h.rate(), Some(0.));
            assert_eq!(h.eta(100), None);
            h.record(at(180), "DATAGEN", 480, None, None, [0; 3]);
            assert_eq!(h.rate(), Some(4.));

            h.record(at(190), "DATAGEN", 1, None, None, [0; 3]);
            assert_eq!(h.rate(), None);
            assert_eq!(h.added(), None);
            h.record(at(200), "DATAGEN", 21, None, None, [0; 3]);
            assert_eq!(h.rate(), Some(2.));
        }
    }

    #[test]
    fn long_sessions_keep_the_first_point_and_recent_samples_exact() {
        let mut h = History::session();
        let start = Instant::now();
        for n in 0..=SESSION_LIMIT as u64 {
            h.record(
                start + Duration::from_secs(10 * n),
                "SPRT",
                10 * n,
                None,
                None,
                [0; 3],
            );
        }
        assert_eq!(h.points.front().unwrap().at, start);
        assert!(h.points.len() < SESSION_LIMIT && h.points.len() > SESSION_LIMIT / 2);
        assert_eq!(h.added(), Some(10));
        assert_eq!(h.rate(), Some(1.));
        assert!(
            h.points
                .iter()
                .rev()
                .take(1000)
                .enumerate()
                .all(|(n, p)| p.games == (SESSION_LIMIT - n) as u64 * 10)
        );
    }

    #[test]
    fn history_is_bounded_and_resets_with_the_game_counter() {
        let mut h = History::default();
        let now = Instant::now();
        for n in 1..=200 {
            h.record(now, "GAMES", n, Some(1.), None, [0; 3]);
        }
        assert_eq!(h.points.len(), LIMIT);
        assert_eq!(h.rate(), None);
        h.record(now, "GAMES", 1, Some(-1.), None, [0; 3]);
        assert_eq!(h.points.len(), 1);
        assert_eq!(h.added(), None);
    }
}
