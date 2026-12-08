//! Async token-bucket rate limiter shared by every worker of every task.
//!
//! `Throttle` is a single bucket: refill happens lazily on `acquire`, based
//! on elapsed wall time, capped at a one-second burst to prevent banking an
//! unbounded credit while idle. When tokens suffice, `acquire` returns
//! immediately; otherwise it sleeps just long enough to earn the deficit.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

#[derive(Debug)]
struct BucketState {
    /// bytes per second; 0 = unlimited (fast path, never blocks).
    rate: u64,
    tokens: f64,
    last_refill: Instant,
}

impl BucketState {
    fn refill(&mut self, now: Instant) {
        if self.rate == 0 {
            return;
        }
        let elapsed = now.saturating_duration_since(self.last_refill).as_secs_f64();
        if elapsed <= 0.0 {
            return;
        }
        // Cap at one full second of tokens; idle time must not create credit.
        let cap = self.rate as f64;
        self.tokens = (self.tokens + elapsed * self.rate as f64).min(cap);
        self.last_refill = now;
    }
}

#[derive(Debug)]
struct ThrottleInner {
    state: Mutex<BucketState>,
    notified: Notify,
}

/// A cloneable handle to a shared rate limiter.
#[derive(Debug, Clone)]
pub struct Throttle {
    inner: Arc<ThrottleInner>,
}

impl Default for Throttle {
    fn default() -> Self {
        Self::unlimited()
    }
}

impl Throttle {
    pub fn unlimited() -> Self {
        Self::from_raw(BucketState {
            rate: 0,
            tokens: 0.0,
            last_refill: tokio::time::Instant::now(),
        })
    }

    /// `bytes_per_sec == 0` means unlimited.
    pub fn with_rate(bytes_per_sec: u64) -> Self {
        Self::from_raw(BucketState {
            rate: bytes_per_sec,
            tokens: 0.0,
            last_refill: tokio::time::Instant::now(),
        })
    }

    fn from_raw(state: BucketState) -> Self {
        Self {
            inner: Arc::new(ThrottleInner {
                state: Mutex::new(state),
                notified: Notify::new(),
            }),
        }
    }

    pub fn is_unlimited(&self) -> bool {
        self.inner.state.lock().unwrap().rate == 0
    }

    pub fn rate_bps(&self) -> u64 {
        self.inner.state.lock().unwrap().rate
    }

    /// Change the rate at runtime (shared across all clones). Wakes blocked
    /// acquirers so they can re-evaluate with the new rate.
    pub fn set_rate(&self, bytes_per_sec: u64) {
        {
            let mut st = self.inner.state.lock().unwrap();
            st.rate = bytes_per_sec;
            if bytes_per_sec == 0 {
                st.tokens = 0.0;
            }
            st.last_refill = tokio::time::Instant::now();
        }
        self.inner.notified.notify_waiters();
    }

    /// Wait until `bytes` tokens are granted. With an unlimited bucket this
    /// is a cheap lock-free-ish fast path.
    ///
    /// A request may be **larger than the one-second bucket capacity**
    /// (e.g. a 1 MiB chunk under a 512 KB/s limit): tokens are then taken
    /// in successive refills instead of waiting for an impossible sum.
    pub async fn acquire(&self, bytes: usize) {
        let mut remaining = bytes as f64;
        while remaining > 0.0 {
            let wait = {
                let mut st = self.inner.state.lock().unwrap();
                if st.rate == 0 {
                    return; // unlimited fast path
                }
                st.refill(tokio::time::Instant::now());
                if st.tokens > 0.0 {
                    let take = st.tokens.min(remaining);
                    st.tokens -= take;
                    remaining -= take;
                }
                if remaining <= 0.0 {
                    None
                } else {
                    // Bucket caps at one second of rate; sleep just enough to
                    // earn the next slice (never more than the cap).
                    let cap = st.rate as f64;
                    let secs = (remaining.min(cap) / st.rate as f64).max(0.001);
                    Some(Duration::from_secs_f64(secs))
                }
            };
            match wait {
                None => return,
                Some(delay) => {
                    // Sleep the deficit, but also wake if the rate changed.
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        _ = self.inner.notified.notified() => {}
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unlimited_never_blocks() {
        let t = Throttle::unlimited();
        t.acquire(1_000_000_000).await;
        t.acquire(1_000_000_000).await;
    }

    #[tokio::test]
    async fn limited_rate_takes_time() {
        // Real-clock version (small quotas, generous bounds): 4 MB/s and two
        // 1.2 MB grants must take ~0.6 s, but always less than 5 s even on a
        // slow machine.
        let t = Throttle::with_rate(4_000_000);
        let start = std::time::Instant::now();
        t.acquire(1_200_000).await;
        t.acquire(1_200_000).await;
        let elapsed = start.elapsed();
        assert!(
            elapsed >= std::time::Duration::from_millis(450),
            "expected ≥450ms for two 0.3s grants, got {elapsed:?}"
        );
        assert!(elapsed < std::time::Duration::from_secs(5), "got {elapsed:?}");
    }

    #[tokio::test]
    async fn unlimited_acquires_never_block() {
        let t = Throttle::unlimited();
        let t2 = t.clone();
        t2.set_rate(0); // stays unlimited
        t.acquire(1 << 30).await;
        t2.acquire(1 << 30).await;
    }

    #[tokio::test]
    async fn acquire_can_exceed_one_second_bucket() {
        // A request larger than one second of rate (the bucket capacity)
        // must complete instead of waiting for an impossible sum.
        let t = Throttle::with_rate(1_000_000); // 1 MB/s, 1 MB bucket
        let start = std::time::Instant::now();
        tokio::time::timeout(Duration::from_secs(5), t.acquire(1_200_000))
            .await
            .expect("acquire must not hang when bytes > bucket capacity");
        assert!(start.elapsed() >= Duration::from_millis(1000));
    }

    #[tokio::test(start_paused = true)]
    async fn set_rate_wakes_waiters() {
        let t = Throttle::with_rate(1); // one byte per second
        let t2 = t.clone();
        let waiter = tokio::spawn(async move { t2.acquire(10_000).await });

        tokio::time::sleep(Duration::from_secs(1)).await;
        t.set_rate(1_000_000); // lift the limit
        waiter.await.unwrap();
    }
}
