//! Whole-run tick-time histogram (Phase 1, review B10/M5).
//!
//! The 120-sample window in [`super::tick_domains`] only reports the recent
//! past, and its "p99" over 120 samples is the second-largest tick of about
//! four seconds. This histogram records every tick of the run in log-linear
//! buckets, the HDR histogram layout: values under 128 µs are exact, and
//! above that each power of two is split into 64 buckets, so a reported
//! percentile is at most 1/64 (about 1.6%) above the true value. Recording
//! is one index computation and one add; memory is fixed (about 10 KiB).
//!
//! In-house rather than the `hdrhistogram` crate: the needed part is ~100
//! lines, and the server keeps its dependency list short (ADR-0077).

use serde::Serialize;

/// Values at or above this many microseconds (60 s) share the top bucket.
const MAX_TRACKED_US: u64 = 60_000_000;
const LINEAR_BUCKETS: usize = 128;
const SUB_BUCKETS: usize = 64;
const SUB_BITS: u32 = 6;

/// Bucket for a value. Exact below 128; then 64 buckets per power of two.
fn bucket_of(value_us: u64) -> usize {
    let v = value_us.min(MAX_TRACKED_US);
    if v < LINEAR_BUCKETS as u64 {
        return v as usize;
    }
    let msb = 63 - v.leading_zeros();
    let top = (v >> (msb - SUB_BITS)) as usize; // 64..=127
    LINEAR_BUCKETS + (msb as usize - 7) * SUB_BUCKETS + (top - SUB_BUCKETS)
}

/// Highest value that falls in `bucket` (what a percentile reports).
fn bucket_upper(bucket: usize) -> u64 {
    if bucket < LINEAR_BUCKETS {
        return bucket as u64;
    }
    let k = (bucket - LINEAR_BUCKETS) / SUB_BUCKETS;
    let top = (SUB_BUCKETS + (bucket - LINEAR_BUCKETS) % SUB_BUCKETS) as u64;
    let shift = k as u32 + 1;
    ((top + 1) << shift) - 1
}

fn bucket_count() -> usize {
    bucket_of(MAX_TRACKED_US) + 1
}

/// Percentiles of one histogram, in milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct TickPercentilesMs {
    pub count: u64,
    pub mean_ms: f64,
    pub p50_ms: f64,
    pub p90_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub p999_ms: f64,
    pub max_ms: f64,
}

#[derive(Clone, Debug)]
pub struct TickHistogram {
    counts: Vec<u64>,
    total: u64,
    sum_us: u64,
    max_us: u64,
}

impl Default for TickHistogram {
    fn default() -> Self {
        Self::new()
    }
}

impl TickHistogram {
    #[must_use]
    pub fn new() -> Self {
        Self {
            counts: vec![0; bucket_count()],
            total: 0,
            sum_us: 0,
            max_us: 0,
        }
    }

    pub fn record(&mut self, value_us: u64) {
        self.counts[bucket_of(value_us)] += 1;
        self.total += 1;
        self.sum_us = self.sum_us.saturating_add(value_us);
        self.max_us = self.max_us.max(value_us);
    }

    pub fn clear(&mut self) {
        self.counts.iter_mut().for_each(|c| *c = 0);
        self.total = 0;
        self.sum_us = 0;
        self.max_us = 0;
    }

    #[must_use]
    #[cfg(test)]
    pub fn count(&self) -> u64 {
        self.total
    }

    /// Smallest bucket upper bound with at least `q` of the samples at or
    /// below it, capped at the largest value recorded. 0 when empty.
    #[must_use]
    pub fn value_at_quantile_us(&self, q: f64) -> u64 {
        if self.total == 0 {
            return 0;
        }
        let rank = ((q.clamp(0.0, 1.0) * self.total as f64).ceil() as u64).max(1);
        let mut seen = 0u64;
        for (bucket, &n) in self.counts.iter().enumerate() {
            seen += n;
            if seen >= rank {
                return bucket_upper(bucket).min(self.max_us);
            }
        }
        self.max_us
    }

    #[must_use]
    pub fn percentiles(&self) -> TickPercentilesMs {
        let ms = |us: u64| us as f64 / 1000.0;
        TickPercentilesMs {
            count: self.total,
            mean_ms: if self.total == 0 {
                0.0
            } else {
                ms(self.sum_us) / self.total as f64
            },
            p50_ms: ms(self.value_at_quantile_us(0.50)),
            p90_ms: ms(self.value_at_quantile_us(0.90)),
            p95_ms: ms(self.value_at_quantile_us(0.95)),
            p99_ms: ms(self.value_at_quantile_us(0.99)),
            p999_ms: ms(self.value_at_quantile_us(0.999)),
            max_ms: ms(self.max_us),
        }
    }

    /// Non-empty buckets as `[upper_us, count]`, ascending. Sums of these
    /// over any span of seconds give that span's histogram exactly.
    #[must_use]
    pub fn sparse_buckets(&self) -> Vec<[u64; 2]> {
        self.counts
            .iter()
            .enumerate()
            .filter(|(_, n)| **n > 0)
            .map(|(bucket, n)| [bucket_upper(bucket), *n])
            .collect()
    }
}

/// `tick_histogram.json`: the whole run so far.
#[derive(Clone, Debug, Serialize)]
pub struct TickHistogramArtifact {
    pub schema: u32,
    pub wall_secs: f64,
    pub unit: &'static str,
    pub relative_precision: f64,
    pub run: TickPercentilesMs,
    pub buckets: Vec<[u64; 2]>,
    /// Artifact batches the writer thread could not take so far. A dropped
    /// batch loses its JSON snapshots, but not ticks: the interval histogram
    /// is kept and goes out with the next batch.
    pub artifact_batches_dropped: u64,
}

/// One `tick_histogram.ndjson` line: the last interval and the run so far.
#[derive(Clone, Debug, Serialize)]
pub struct TickHistogramInterval {
    pub schema: u32,
    pub wall_secs: f64,
    pub interval: TickPercentilesMs,
    pub run: TickPercentilesMs,
    /// The interval's buckets, `[upper_us, count]`. Add lines over a span to
    /// get that span's exact histogram (`tools/tick_histogram_window.py`).
    /// After a dropped batch the next line also holds the dropped interval's
    /// ticks, so no tick is lost, only attributed to the later time.
    pub buckets: Vec<[u64; 2]>,
    pub artifact_batches_dropped: u64,
}

pub const TICK_HISTOGRAM_SCHEMA: u32 = 1;
pub const TICK_HISTOGRAM_RELATIVE_PRECISION: f64 = 1.0 / SUB_BUCKETS as f64;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_are_monotonic_and_cover_their_values() {
        let mut last = None;
        for v in (0..5_000u64).chain((5_000..MAX_TRACKED_US).step_by(997)) {
            let b = bucket_of(v);
            assert!(v <= bucket_upper(b), "value {v} above its bucket {b}");
            if b > 0 {
                assert!(v > bucket_upper(b - 1), "value {v} fits the bucket below");
            }
            if let Some(prev) = last {
                assert!(b >= prev, "bucket order breaks at {v}");
            }
            last = Some(b);
        }
    }

    #[test]
    fn relative_error_is_within_one_sub_bucket() {
        for v in [127u64, 128, 129, 1_000, 8_333, 25_000, 33_333, 1_000_000] {
            let upper = bucket_upper(bucket_of(v));
            let err = (upper - v) as f64 / v.max(1) as f64;
            assert!(err <= TICK_HISTOGRAM_RELATIVE_PRECISION, "v={v} err={err}");
        }
    }

    #[test]
    fn percentiles_match_a_sorted_reference() {
        let mut h = TickHistogram::new();
        let mut values: Vec<u64> = (0..10_000u64).map(|i| (i * 7919) % 40_000 + 50).collect();
        for &v in &values {
            h.record(v);
        }
        values.sort_unstable();
        for q in [0.5, 0.9, 0.95, 0.99, 0.999] {
            let rank = ((q * values.len() as f64).ceil() as usize).max(1);
            let exact = values[rank - 1];
            let got = h.value_at_quantile_us(q);
            assert!(got >= exact, "q={q} got={got} exact={exact}");
            let err = (got - exact) as f64 / exact as f64;
            assert!(err <= TICK_HISTOGRAM_RELATIVE_PRECISION, "q={q} err={err}");
        }
        assert_eq!(h.value_at_quantile_us(1.0), *values.last().unwrap());
    }

    #[test]
    fn one_slow_tick_in_a_thousand_sets_p999_not_p99() {
        let mut h = TickHistogram::new();
        for _ in 0..999 {
            h.record(5_000);
        }
        h.record(80_000);
        let p = h.percentiles();
        assert!((p.p99_ms - 5.0).abs() < 0.1, "p99 {}", p.p99_ms);
        assert!(p.p999_ms <= 5.1, "p999 is the 999th value: {}", p.p999_ms);
        assert!((p.max_ms - 80.0).abs() < f64::EPSILON);
    }

    #[test]
    fn sparse_buckets_sum_to_the_count_and_clear_resets() {
        let mut h = TickHistogram::new();
        for v in [10u64, 10, 500, 70_000_000] {
            h.record(v);
        }
        let sum: u64 = h.sparse_buckets().iter().map(|[_, n]| n).sum();
        assert_eq!(sum, 4);
        h.clear();
        assert_eq!(h.count(), 0);
        assert!(h.sparse_buckets().is_empty());
        assert_eq!(h.value_at_quantile_us(0.99), 0);
    }
}
