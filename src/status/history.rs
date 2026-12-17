//! Session-local observations. Neither index HTML nor workload JSON supplies a
//! time series. Use elapsed monotonic time, including slow or missed refreshes.
use super::{Summary, Test};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::Instant,
};

const LIMIT: usize = 120;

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
    fn observe_row(&mut self, row: &Summary, at: Instant) {
        if let Some(games) = row.games {
            self.record(at, games, row.elo, row.llr, row.tri.unwrap_or_default());
        } else {
            self.points.clear();
        }
    }

    pub fn observe_test(&mut self, test: &Test, at: Instant) {
        if test.state() == "Pending" {
            self.points.clear();
        } else {
            let llr = (test.test_mode == "SPRT").then_some(test.currentllr);
            self.record(at, test.games, test.elo(), llr, test.tri);
        }
    }

    fn record(
        &mut self,
        at: Instant,
        games: u64,
        elo: Option<f64>,
        llr: Option<f64>,
        tri: [u64; 3],
    ) {
        if self.points.back().is_some_and(|last| last.games > games) {
            // A server-side restart invalidates both the rate and the old graph.
            self.points.clear();
        }
        if self.points.len() == LIMIT {
            self.points.pop_front();
        }
        // Average over the most recent 30 seconds, or one polling interval
        // when it is longer. Avoid unstable estimates on immediate key repeats.
        let rate = self
            .points
            .iter()
            .find(|p| at.duration_since(p.at).as_secs_f64() <= 30.0)
            .or_else(|| self.points.back())
            .and_then(|p| {
                let elapsed = at.duration_since(p.at).as_secs_f64();
                (elapsed >= 0.5).then(|| (games - p.games) as f64 / elapsed)
            });
        self.points.push_back(Sample {
            at,
            games,
            elo,
            llr,
            tri,
            rate,
        });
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
    use std::time::Duration;

    #[test]
    fn rolling_rate_uses_real_intervals_and_survives_idle_polls() {
        let mut h = History::default();
        let start = Instant::now();
        let at = |t| start + Duration::from_secs(t);
        h.record(at(0), 8, None, Some(-1.), [0; 3]);
        assert_eq!(h.added(), None);
        assert_eq!(h.eta(10), None);
        h.record(at(4), 16, None, Some(1.), [0; 3]);
        h.record(at(10), 20, None, Some(0.), [0; 3]);
        assert_eq!(h.rate(), Some(1.2));
        assert_eq!(h.eta(10), Some(9));
        assert_eq!(h.added(), Some(4));
        h.record(at(41), 20, None, Some(0.), [0; 3]);
        assert_eq!(h.rate(), Some(0.));
        assert_eq!(h.eta(10), None);
        h.record(at(75), 88, None, Some(0.), [0; 3]);
        assert_eq!(h.rate(), Some(2.));
        assert_eq!(h.eta(0), None);
    }

    #[test]
    fn history_is_bounded_and_resets_with_the_game_counter() {
        let mut h = History::default();
        let now = Instant::now();
        for n in 1..=200 {
            h.record(now, n, Some(1.), None, [0; 3]);
        }
        assert_eq!(h.points.len(), LIMIT);
        assert_eq!(h.rate(), None);
        h.record(now, 1, Some(-1.), None, [0; 3]);
        assert_eq!(h.points.len(), 1);
        assert_eq!(h.added(), None);
    }
}
