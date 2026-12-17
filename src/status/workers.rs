//! Derive per-test capacity from a single worker directory. The index totals
//! include other workloads, and the workload API doesn't report thread counts.
use super::{Kind, selector, text, workload_id};
use anyhow::{Result, ensure};
use scraper::Html;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Capacity {
    pub workers: usize,
    pub threads: Option<u64>,
    pub mnps: Option<f64>,
}

impl Default for Capacity {
    fn default() -> Self {
        Self {
            workers: 0,
            threads: Some(0),
            mnps: Some(0.),
        }
    }
}

impl Capacity {
    fn add(&mut self, threads: Option<u64>, speed: Option<f64>) {
        self.workers += 1;
        self.threads = self.threads.and_then(|n| n.checked_add(threads?));
        self.mnps = self
            .mnps
            .and_then(|n| Some(n + threads? as f64 * speed?))
            .filter(|v| v.is_finite());
    }
}

// A worker reports the average of its two single-thread bench speeds.
// Both are rounded for display. Zero is the placeholder before benchmarking.
fn mnps(value: &str) -> Option<f64> {
    let value = value.trim().to_ascii_lowercase();
    let value = value.strip_suffix("nps").unwrap_or(&value).trim();
    let (number, scale) = match value.chars().last()? {
        'g' => (&value[..value.len() - 1], 1e3),
        'm' => (&value[..value.len() - 1], 1.),
        'k' => (&value[..value.len() - 1], 1e-3),
        _ => (value, 1e-6),
    };
    let speed = number.trim().parse::<f64>().ok()? * scale;
    (speed > 0. && speed.is_finite()).then_some(speed)
}

#[derive(Default)]
pub(super) struct Workers(HashMap<u64, Capacity>);

impl Workers {
    // Absence from a valid directory means idle. An unreachable or
    // unrecognized directory never produces a Workers value.
    pub fn for_test(&self, id: u64) -> Capacity {
        self.0.get(&id).copied().unwrap_or_default()
    }

    pub fn parse(page: &Html, kind: Kind) -> Result<Self> {
        let mut workers = Self::default();
        let mut recognized = page
            .select(&selector("#live-workers .tests-empty"))
            .any(|e| text(e).eq_ignore_ascii_case("No workers connected"));
        let links = selector("a[href]");
        let cells = selector("td");
        let rows = selector("tr");
        let headers = selector("th");
        for table in page.select(&selector("table")) {
            let Some(header) = table
                .select(&rows)
                .find(|r| r.select(&headers).next().is_some())
            else {
                continue;
            };
            let labels: Vec<_> = header
                .select(&headers)
                .map(|c| text(c).to_ascii_lowercase())
                .collect();
            let column = |name: &str| labels.iter().position(|s| s == name);
            let Some(job) = column("workload").or_else(|| column("current job")) else {
                continue;
            };
            let Some(threads) = column("threads").or_else(|| column("capacity")) else {
                continue;
            };
            recognized = true;
            let (pair, dev, base) = (column("nps"), column("dev nps"), column("base nps"));
            for row in table.select(&rows) {
                let fields: Vec<_> = row.select(&cells).collect();
                let Some(id) = fields
                    .get(job)
                    .and_then(|c| c.select(&links).find_map(|a| workload_id(a, kind)))
                else {
                    continue;
                };
                let field = |i| fields.get(i).copied().map(text);
                let count = field(threads)
                    .and_then(|s| s.split_whitespace().next()?.parse().ok())
                    .filter(|&n| n > 0);
                // The speed pair is displayed either together or in separate columns.
                let speeds = if let Some(pair) = pair {
                    field(pair).and_then(|s| {
                        let (dev, base) = s.split_once('/')?;
                        mnps(dev).zip(mnps(base))
                    })
                } else {
                    let speed = |col: Option<usize>| mnps(&field(col?)?);
                    speed(dev).zip(speed(base))
                };
                workers
                    .0
                    .entry(id)
                    .or_default()
                    .add(count, speeds.map(|(d, b)| (d + b) / 2.));
            }
        }
        ensure!(recognized, "Unrecognized worker directory");
        Ok(workers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MACHINES: &str = include_str!("../../tests/fixtures/machines.html");
    const WORKERS: &str = include_str!("../../tests/fixtures/workers.html");

    #[test]
    fn totals_are_per_test_and_weighted_by_threads_on_both_layouts() {
        for html in [MACHINES, WORKERS] {
            let page = Html::parse_document(html);
            let directory = Workers::parse(&page, Kind::Test).unwrap();
            let t = directory.for_test(1);
            assert_eq!(t.workers, 2);
            assert_eq!(t.threads, Some(32));
            assert!((t.mnps.unwrap() - 31.6).abs() < 1e-6);
            assert_eq!(directory.for_test(4), Capacity::default());
            let datagens = Workers::parse(&page, Kind::DataGen).unwrap();
            assert_eq!(datagens.for_test(1), Capacity::default());
            assert_eq!(
                datagens.for_test(4),
                Capacity {
                    workers: 1,
                    threads: Some(32),
                    mnps: Some(80.0)
                }
            );
            assert_eq!(
                directory.for_test(5),
                Capacity {
                    workers: 1,
                    threads: Some(16),
                    mnps: None
                }
            );
        }
    }

    #[test]
    fn incomplete_benchmarks_never_report_a_partial_total() {
        let one_missing = WORKERS.replacen("900Knps", "—", 1);
        let t = Workers::parse(&Html::parse_document(&one_missing), Kind::Test)
            .unwrap()
            .for_test(1);
        assert_eq!(
            t,
            Capacity {
                workers: 2,
                threads: Some(32),
                mnps: None
            }
        );
        let missing_threads = MACHINES.replace("<td>8</td>", "<td>?</td>");
        let t = Workers::parse(&Html::parse_document(&missing_threads), Kind::Test)
            .unwrap()
            .for_test(1);
        assert_eq!(
            t,
            Capacity {
                workers: 2,
                threads: None,
                mnps: None
            }
        );
        assert_eq!(mnps("2.3Gnps"), Some(2300.));
        assert_eq!(mnps("512nps"), Some(0.000512));
        assert_eq!(mnps("NaN"), None);
    }

    #[test]
    fn empty_and_inaccessible_directories_are_distinct() {
        let empty =
            "<div id='live-workers'><div class='tests-empty'>No workers connected</div></div>";
        let page = Workers::parse(&Html::parse_document(empty), Kind::Test).unwrap();
        assert_eq!(page.for_test(1), Capacity::default());
        assert!(Workers::parse(&Html::parse_document("<p>Sign in</p>"), Kind::Test).is_err());
    }
}
