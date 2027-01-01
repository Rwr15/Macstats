use std::time::{Duration, Instant};

/// Fixed-capacity timestamped ring buffer with zero heap allocations after creation.
#[derive(Debug, Clone)]
pub struct RingBuffer<T: Copy, const N: usize> {
    buf: [Option<(Instant, T)>; N],
    head: usize,
    len: usize,
}

impl<T: Copy, const N: usize> Default for RingBuffer<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy, const N: usize> RingBuffer<T, N> {
    /// Creates an empty ring buffer backed by an inline fixed-size array.
    pub fn new() -> Self {
        Self {
            buf: [const { None }; N],
            head: 0,
            len: 0,
        }
    }

    /// Appends a sample, overwriting the oldest entry when full.
    pub fn push(&mut self, ts: Instant, value: T) {
        if N == 0 {
            return;
        }
        if self.len < N {
            let idx = (self.head + self.len) % N;
            self.buf[idx] = Some((ts, value));
            self.len += 1;
        } else {
            self.buf[self.head] = Some((ts, value));
            self.head = (self.head + 1) % N;
        }
    }

    /// Number of samples currently stored.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no samples are stored.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Iterates over stored `(timestamp, value)` pairs from oldest to newest.
    pub fn iter(&self) -> impl Iterator<Item = (Instant, T)> + '_ {
        (0..self.len).filter_map(move |i| self.buf[(self.head + i) % N])
    }

    /// Returns the most recently pushed `(timestamp, value)`, if any.
    pub fn latest(&self) -> Option<(Instant, T)> {
        if self.len == 0 {
            None
        } else {
            self.buf[(self.head + self.len - 1) % N]
        }
    }

    /// Elapsed duration between the oldest and newest stored samples.
    pub fn time_span(&self) -> Duration {
        if self.len < 2 {
            return Duration::ZERO;
        }
        match (self.buf[self.head], self.latest()) {
            (Some((first_ts, _)), Some((last_ts, _))) => {
                last_ts.saturating_duration_since(first_ts)
            }
            _ => Duration::ZERO,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_wraps_without_realloc() {
        let mut rb: RingBuffer<f32, 60> = RingBuffer::new();
        assert!(rb.is_empty());
        assert_eq!(rb.latest(), None);

        let base = Instant::now();
        for i in 0..65 {
            rb.push(base + Duration::from_secs(i), i as f32);
        }

        assert_eq!(rb.len(), 60);
        assert!(!rb.is_empty());

        let items: Vec<(Instant, f32)> = rb.iter().collect();
        assert_eq!(items.len(), 60);
        assert_eq!(items.first().map(|x| x.1), Some(5.0));
        assert_eq!(items.last().map(|x| x.1), Some(64.0));
        assert_eq!(rb.latest().map(|x| x.1), Some(64.0));
    }

    #[test]
    fn ring_buffer_time_span_tracks_first_to_last() {
        let mut rb: RingBuffer<f32, 60> = RingBuffer::new();
        let base = Instant::now();

        assert_eq!(rb.time_span(), Duration::ZERO);
        rb.push(base, 1.0);
        assert_eq!(rb.time_span(), Duration::ZERO);

        rb.push(base + Duration::from_secs(2), 2.0);
        rb.push(base + Duration::from_secs(4), 3.0);
        assert_eq!(rb.time_span(), Duration::from_secs(4));
    }
}
