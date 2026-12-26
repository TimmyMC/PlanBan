//! When a check that the board repeats is due.

use std::time::Duration;

use tokio::time::Instant;

/// The shortest wait after a failure, unless the operator asks.
const RETRY: Duration = Duration::from_secs(60);

pub(super) struct Timer {
    /// When the last check began, or ended if it failed.
    last: Instant,
    failed: bool,
    /// Something happened, so don't wait for the interval.
    soon: bool,
    /// The operator asked, so don't wait at all.
    now: bool,
}

impl Timer {
    /// A check that is due at once.
    pub(super) fn new() -> Self {
        Timer {
            last: Instant::now(),
            failed: false,
            soon: true,
            now: false,
        }
    }

    pub(super) fn soon(&mut self) {
        self.soon = true;
    }

    pub(super) fn now(&mut self) {
        self.now = true;
    }

    /// Whether it is due for a reason other than its interval.
    pub(super) fn asked(&self) -> bool {
        self.soon || self.now
    }

    /// Requests that arrive from here on are for the next check.
    pub(super) fn begin(&mut self) {
        *self = Timer {
            soon: false,
            ..Timer::new()
        };
    }

    pub(super) fn end(&mut self, worked: bool) {
        if !worked {
            self.last = Instant::now();
            self.failed = true;
        }
    }

    pub(super) fn due(&self, every: Duration) -> Instant {
        let wait = if self.soon { Duration::ZERO } else { every };
        match (self.now, self.failed) {
            (true, _) => self.last,
            (_, true) => self.last + wait.max(RETRY),
            _ => self.last + wait,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY: Duration = Duration::from_secs(10);

    #[tokio::test(start_paused = true)]
    async fn a_failure_delays_everything_but_the_operator() {
        let waits = |timer: &Timer, every| timer.due(every) - Instant::now();
        let mut timer = Timer::new();
        assert_eq!(waits(&timer, EVERY), Duration::ZERO);
        timer.begin();
        assert_eq!(waits(&timer, EVERY), EVERY);
        // Asked for while it runs: again right after it.
        timer.soon();
        timer.end(true);
        assert_eq!(waits(&timer, EVERY), Duration::ZERO);

        timer.begin();
        tokio::time::advance(EVERY * 3).await;
        timer.end(false);
        assert_eq!(waits(&timer, EVERY), RETRY);
        assert_eq!(waits(&timer, RETRY * 5), RETRY * 5);
        timer.soon();
        assert_eq!(waits(&timer, RETRY * 5), RETRY);
        timer.now();
        assert_eq!(waits(&timer, EVERY), Duration::ZERO);
        timer.begin();
        timer.end(true);
        assert_eq!(waits(&timer, EVERY), EVERY);
    }
}
