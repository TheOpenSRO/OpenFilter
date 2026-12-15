//! Token buckets: every rate limit in the filter is one of these.

use serde::{Deserialize, Serialize};

/// A rate limit: `burst` at once, refilled at `per_second`.
///
/// A bucket starts full. Each unit of work takes one token (or, for a byte
/// limit, one token a byte); work is refused while the bucket holds too few.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rate {
    /// The most that can be spent at once: the bucket's size.
    pub burst: u32,
    /// Tokens added each second.
    pub per_second: f64,
}

impl Rate {
    /// Why this is not a usable rate (`Ok` when it is).
    pub fn validate(&self) -> Result<(), String> {
        if self.burst == 0 {
            return Err("burst must be at least 1".to_string());
        }
        if !self.per_second.is_finite() || self.per_second <= 0.0 {
            return Err("per_second must be a number above 0".to_string());
        }
        Ok(())
    }
}

/// One bucket's state. The [`Rate`] is passed to each call, not stored, so a
/// changed limit applies to buckets that already exist.
#[derive(Clone, Copy, Debug)]
pub struct TokenBucket {
    tokens: f64,
    last_ms: u64,
}

impl TokenBucket {
    /// A full bucket.
    pub fn new(rate: &Rate, now_ms: u64) -> Self {
        TokenBucket {
            tokens: f64::from(rate.burst),
            last_ms: now_ms,
        }
    }

    fn refill(&mut self, rate: &Rate, now_ms: u64) {
        // A clock that steps back adds nothing.
        let elapsed_ms = now_ms.saturating_sub(self.last_ms);
        if now_ms > self.last_ms {
            self.last_ms = now_ms;
        }
        let cap = f64::from(rate.burst);
        let added = rate.per_second * (elapsed_ms as f64) / 1000.0;
        self.tokens = (self.tokens + added).min(cap);
    }

    /// Takes `cost` tokens if the bucket holds them. A refusal takes nothing.
    pub fn try_take(&mut self, rate: &Rate, now_ms: u64, cost: f64) -> bool {
        self.refill(rate, now_ms);
        if self.tokens >= cost {
            self.tokens -= cost;
            true
        } else {
            false
        }
    }

    /// How many tokens the bucket holds at `now_ms`, taking none.
    pub fn available(&mut self, rate: &Rate, now_ms: u64) -> f64 {
        self.refill(rate, now_ms);
        self.tokens
    }

    /// Whether the bucket is full again: nothing would be lost by forgetting
    /// it.
    pub fn is_full(&mut self, rate: &Rate, now_ms: u64) -> bool {
        self.refill(rate, now_ms);
        self.tokens >= f64::from(rate.burst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: Rate = Rate {
        burst: 3,
        per_second: 2.0,
    };

    #[test]
    fn starts_full_and_refuses_past_the_burst() {
        let mut b = TokenBucket::new(&RATE, 1_000);
        assert!(b.try_take(&RATE, 1_000, 1.0));
        assert!(b.try_take(&RATE, 1_000, 1.0));
        assert!(b.try_take(&RATE, 1_000, 1.0));
        assert!(!b.try_take(&RATE, 1_000, 1.0));
    }

    #[test]
    fn refills_at_the_rate() {
        let mut b = TokenBucket::new(&RATE, 0);
        for _ in 0..3 {
            assert!(b.try_take(&RATE, 0, 1.0));
        }
        // 2 a second: one token after 500 ms, not before.
        assert!(!b.try_take(&RATE, 499, 1.0));
        assert!(b.try_take(&RATE, 500, 1.0));
        assert!(!b.try_take(&RATE, 500, 1.0));
        assert!(b.try_take(&RATE, 1_000, 1.0));
    }

    #[test]
    fn never_holds_more_than_the_burst() {
        let mut b = TokenBucket::new(&RATE, 0);
        // An hour idle is still only three.
        for _ in 0..3 {
            assert!(b.try_take(&RATE, 3_600_000, 1.0));
        }
        assert!(!b.try_take(&RATE, 3_600_000, 1.0));
    }

    #[test]
    fn a_refusal_takes_nothing() {
        let mut b = TokenBucket::new(&RATE, 0);
        assert!(!b.try_take(&RATE, 0, 4.0));
        assert!(b.try_take(&RATE, 0, 3.0));
    }

    #[test]
    fn a_clock_that_steps_back_adds_nothing_and_does_not_panic() {
        let mut b = TokenBucket::new(&RATE, 10_000);
        for _ in 0..3 {
            assert!(b.try_take(&RATE, 10_000, 1.0));
        }
        assert!(!b.try_take(&RATE, 5_000, 1.0));
        // Time counts again from the latest moment seen.
        assert!(b.try_take(&RATE, 10_500, 1.0));
    }

    #[test]
    fn a_smaller_limit_applies_to_an_existing_bucket() {
        let mut b = TokenBucket::new(&RATE, 0);
        let tighter = Rate {
            burst: 1,
            per_second: 1.0,
        };
        assert!(b.try_take(&tighter, 0, 1.0));
        assert!(!b.try_take(&tighter, 0, 1.0));
    }

    #[test]
    fn reports_full() {
        let mut b = TokenBucket::new(&RATE, 0);
        assert!(b.is_full(&RATE, 0));
        assert!(b.try_take(&RATE, 0, 1.0));
        assert!(!b.is_full(&RATE, 100));
        assert!(b.is_full(&RATE, 500));
    }

    #[test]
    fn reports_what_is_available_without_taking_it() {
        let mut b = TokenBucket::new(&RATE, 0);
        assert_eq!(b.available(&RATE, 0), 3.0);
        assert!(b.try_take(&RATE, 0, 3.0));
        assert_eq!(b.available(&RATE, 0), 0.0);
        assert_eq!(b.available(&RATE, 250), 0.5);
        assert_eq!(b.available(&RATE, 250), 0.5);
    }

    #[test]
    fn validates() {
        assert!(RATE.validate().is_ok());
        assert!(Rate {
            burst: 0,
            per_second: 1.0
        }
        .validate()
        .is_err());
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(Rate {
                burst: 1,
                per_second: bad
            }
            .validate()
            .is_err());
        }
    }
}
