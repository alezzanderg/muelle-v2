//! Frame timings for the test channel's benchmarks: how long each frame
//! took and what it allocated (see `heap`).

use std::time::Duration;

use crate::heap;

pub struct Timer {
    times: Vec<Duration>,
    start: heap::Snapshot,
}

impl Timer {
    /// Ready for `frames` frames; allocations are counted from here.
    pub fn with_capacity(frames: usize) -> Self {
        let times = Vec::with_capacity(frames.max(1));
        Self {
            times,
            start: heap::snapshot(),
        }
    }

    /// Pushes never reallocate within the capacity given, so the timer
    /// itself adds nothing to the counts.
    pub fn add(&mut self, time: Duration) {
        self.times.push(time);
    }

    /// `fotogramas`, average, median, 95th percentile and slowest frame (µs),
    /// allocations and bytes allocated per frame, and the bytes still alive
    /// afterwards.
    pub fn report(mut self) -> String {
        let end = heap::snapshot();
        let frames = self.times.len().max(1);
        self.times.sort_unstable();
        let micros = |time: Duration| time.as_secs_f64() * 1e6;
        let at = |fraction: f64| {
            self.times
                .get(((self.times.len() as f64 - 1.0) * fraction).round() as usize)
                .copied()
                .map_or(0.0, micros)
        };
        let total: Duration = self.times.iter().sum();
        format!(
            "fotogramas={}\nmedia_us={:.0}\nmediana_us={:.0}\np95_us={:.0}\nmax_us={:.0}\n\
             asignaciones_por_fotograma={:.1}\nbytes_vivos_despues={:+}",
            self.times.len(),
            micros(total) / frames as f64,
            at(0.5),
            at(0.95),
            at(1.0),
            end.count.saturating_sub(self.start.count) as f64 / frames as f64,
            end.live as i64 - self.start.live as i64,
        )
    }
}
