//! 指数退避重连策略（用于 `AccountActor` 长连接断线自愈）。

use std::time::Duration;

/// 指数退避状态机：每次失败将等待时间翻倍并封顶到 `max`，恢复成功后 `reset()`。
#[derive(Debug, Clone)]
pub struct ExponentialBackoff {
    initial: Duration,
    max: Duration,
    current: Duration,
    failures: u32,
}

impl ExponentialBackoff {
    /// 创建退避策略（如 `initial = 2s, max = 300s`）。
    #[must_use]
    pub fn new(initial: Duration, max: Duration) -> Self {
        let clamped_initial = initial.min(max);
        Self {
            initial: clamped_initial,
            max,
            current: clamped_initial,
            failures: 0,
        }
    }

    /// 返回本次应等待的退避时长，并把下一次等待时间翻倍（饱和封顶至 `max`）。
    pub fn next_delay(&mut self) -> Duration {
        let delay = self.current;
        self.failures = self.failures.saturating_add(1);
        self.current = self.current.saturating_mul(2).min(self.max);
        delay
    }

    /// 连接/同步成功后重置退避计数与等待时长。
    pub fn reset(&mut self) {
        self.current = self.initial;
        self.failures = 0;
    }

    /// 当前连续失败次数。
    #[must_use]
    pub const fn failures(&self) -> u32 {
        self.failures
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exponential_backoff_doubles_caps_and_resets() {
        let mut backoff = ExponentialBackoff::new(Duration::from_secs(2), Duration::from_secs(10));
        assert_eq!(backoff.next_delay(), Duration::from_secs(2));
        assert_eq!(backoff.next_delay(), Duration::from_secs(4));
        assert_eq!(backoff.next_delay(), Duration::from_secs(8));
        assert_eq!(backoff.next_delay(), Duration::from_secs(10));
        assert_eq!(backoff.next_delay(), Duration::from_secs(10));
        assert_eq!(backoff.failures(), 5);

        backoff.reset();
        assert_eq!(backoff.failures(), 0);
        assert_eq!(backoff.next_delay(), Duration::from_secs(2));
    }
}
