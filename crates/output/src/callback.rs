// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Device work after wakeup, excluding the wait for hardware. One output callback writes;
//! the UI reads and resets without touching the writer's cells. Each cell stores its window
//! in the high half so even a callback spanning a reset belongs to the old window.
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use suhina_session::OutputInfo;

// Exact microseconds through 64, then 32 intervals per doubling (at most 3.125% high).
// The final interval includes u32::MAX. No samples are evicted during a pass.
const BINS: usize = 65 + 26 * 32;

fn bin(us: u32) -> usize {
    let previous = us.saturating_sub(1);
    let shift = 26_u32.saturating_sub(previous.leading_zeros());
    if shift == 0 { us as usize } else { (shift * 32 + (previous >> shift) + 1) as usize }
}

fn upper(index: usize) -> u64 {
    let shift = index.saturating_sub(33) / 32;
    ((index - shift * 32) as u64) << shift
}

#[derive(Default)]
struct Cell(AtomicU64);

impl Cell {
    fn read(&self, window: u32) -> u32 {
        let packed = self.0.load(Ordering::Relaxed);
        if packed >> 32 == u64::from(window) { packed as u32 } else { 0 }
    }

    // Only the serial device callback updates these cells, so no compare/exchange loop.
    fn update(&self, window: u32, change: impl FnOnce(u32) -> u32) {
        let next = change(self.read(window));
        self.0.store((u64::from(window) << 32) | u64::from(next), Ordering::Relaxed);
    }
}

pub(super) struct Timings {
    window: AtomicU32,
    histogram: [Cell; BINS],
    max: Cell,
    misses: Cell,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            window: AtomicU32::new(0),
            histogram: std::array::from_fn(|_| Cell::default()),
            max: Cell::default(),
            misses: Cell::default(),
        }
    }
}

impl Timings {
    pub(super) fn reset(&self) {
        self.window.fetch_add(1, Ordering::AcqRel);
    }

    pub(super) fn start(&self) -> (u32, Instant) {
        (self.window.load(Ordering::Acquire), Instant::now())
    }

    pub(super) fn finish(&self, (window, start): (u32, Instant), frames: usize, rate: u32) {
        self.record(window, start.elapsed(), frames, rate);
    }

    fn record(&self, window: u32, elapsed: Duration, frames: usize, rate: u32) {
        if frames == 0 || rate == 0 {
            return;
        }
        let ns = elapsed.as_nanos();
        let us = u32::try_from(ns.div_ceil(1000)).unwrap_or(u32::MAX);
        if let Some(count) = self.histogram.get(bin(us)) {
            count.update(window, |n| n.saturating_add(1));
        }
        self.max.update(window, |max| max.max(us));
        // Compare before rounding: at 48 kHz, 128 frames last 2666 and 2/3 microseconds.
        if ns * u128::from(rate) > frames as u128 * 1_000_000_000 {
            self.misses.update(window, |n| n.saturating_add(1));
        }
    }

    // As with the other live counters, the last in-flight callback can finish during a read.
    // Take a single copy of each bin so both nearest-rank percentiles share a population.
    pub(super) fn summarize(&self, info: &mut OutputInfo) {
        let window = self.window.load(Ordering::Acquire);
        let bins = self.histogram.each_ref().map(|cell| cell.read(window));
        let count = bins.iter().copied().map(u64::from).sum::<u64>();
        let max = u64::from(self.max.read(window));
        let percentile = |percent: u64| {
            let mut rank = (count * percent).div_ceil(100);
            for (index, &n) in bins.iter().enumerate() {
                rank = rank.saturating_sub(u64::from(n));
                if rank == 0 {
                    return upper(index).min(max);
                }
            }
            max
        };
        info.callback_count = count;
        info.callback_p95_us = percentile(95);
        info.callback_p99_us = percentile(99);
        info.callback_max_us = max;
        info.callback_deadline_misses = u64::from(self.misses.read(window));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn histogram_bounds_cover_every_transition() {
        for index in 0..BINS {
            let end = upper(index).min(u64::from(u32::MAX));
            assert_eq!(bin(end as u32), index);
            if index > 0 {
                assert_eq!(bin((upper(index - 1) + 1) as u32), index);
            }
        }
    }

    #[test]
    fn callback_percentiles_include_the_whole_window_and_reset_drops_in_flight_work() {
        let timings = Timings::default();
        for us in [5; 95].into_iter().chain([23, 23, 23, 23, 3000]) {
            timings.record(0, Duration::from_micros(us), 128, 48_000);
        }
        let mut info = OutputInfo::default();
        timings.summarize(&mut info);
        assert_eq!(info.callback_count, 100);
        assert_eq!((info.callback_p95_us, info.callback_p99_us, info.callback_max_us), (5, 23, 3000));
        assert_eq!(info.callback_deadline_misses, 1);
        timings.reset();
        timings.record(0, Duration::from_secs(1), 128, 48_000);
        timings.summarize(&mut info);
        assert_eq!(info, OutputInfo::default());
        timings.record(1, Duration::from_micros(101), 128, 48_000);
        timings.summarize(&mut info);
        assert_eq!(info.callback_count, 1);
        assert_eq!((info.callback_p95_us, info.callback_p99_us, info.callback_max_us), (101, 101, 101));
    }

    #[test]
    fn deadline_uses_each_device_period_at_nanosecond_precision() {
        let timings = Timings::default();
        timings.record(0, Duration::from_nanos(2_666_666), 128, 48_000);
        timings.record(0, Duration::from_nanos(2_666_667), 128, 48_000);
        timings.record(0, Duration::from_millis(4), 256, 48_000);
        timings.record(0, Duration::from_millis(4), 128, 32_000);
        timings.record(0, Duration::MAX, 0, 48_000);
        timings.record(0, Duration::MAX, 128, 0);
        let mut info = OutputInfo::default();
        timings.summarize(&mut info);
        assert_eq!(info.callback_count, 4);
        assert_eq!(info.callback_deadline_misses, 1);
    }
}
