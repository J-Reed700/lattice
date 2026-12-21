//! Runtime configuration parser and policy overrides for Meridian Ledger.

pub const ENTERPRISE_GRACE_PERIOD_DAYS: u32 = 14;
pub const MIN_GRACE_PERIOD_DAYS: u32 = 3;
pub const MIN_WEBHOOK_TIMEOUT_MS: u64 = 1_000;
pub const MAX_WEBHOOK_TIMEOUT_MS: u64 = 30_000;
pub const MAX_BACKOFF_SECS: u64 = 3_600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerConfig {
    pub grace_period_days: u32,
    pub tax_rate_bps: u32,
    pub default_currency: String,
    pub max_retry_attempts: u32,
    pub retry_base_delay_secs: u64,
    pub batch_size: usize,
    pub payout_cutoff_hour_utc: i32,
    pub webhook_timeout_ms: u64,
}

impl Default for LedgerConfig {
    fn default() -> Self {
        Self {
            grace_period_days: 7,
            tax_rate_bps: 825,
            default_currency: "USD".to_string(),
            max_retry_attempts: 5,
            retry_base_delay_secs: 30,
            batch_size: 250,
            payout_cutoff_hour_utc: 16,
            webhook_timeout_ms: 5_000,
        }
    }
}

impl LedgerConfig {
    /// Parses simple `key = value` lines from `defaults.toml`, falling back to
    /// defaults for any omitted key.
    pub fn parse_config(raw: &str) -> Self {
        let mut cfg = Self::default();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
                continue;
            }
            let Some((key, value)) = trimmed.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let val = value.trim().trim_matches('"');
            match key {
                "grace_period_days" => {
                    if let Ok(v) = val.parse() {
                        cfg.grace_period_days = v;
                    }
                }
                "tax_rate_bps" => {
                    if let Ok(v) = val.parse() {
                        cfg.tax_rate_bps = v;
                    }
                }
                "default_currency" => cfg.default_currency = val.to_string(),
                "max_retry_attempts" => {
                    if let Ok(v) = val.parse() {
                        cfg.max_retry_attempts = v;
                    }
                }
                "retry_base_delay_secs" => {
                    if let Ok(v) = val.parse() {
                        cfg.retry_base_delay_secs = v;
                    }
                }
                "batch_size" => {
                    if let Ok(v) = val.parse() {
                        cfg.batch_size = v;
                    }
                }
                "payout_cutoff_hour_utc" => {
                    if let Ok(v) = val.parse() {
                        cfg.payout_cutoff_hour_utc = v;
                    }
                }
                "webhook_timeout_ms" => {
                    if let Ok(v) = val.parse() {
                        cfg.webhook_timeout_ms = v;
                    }
                }
                _ => {}
            }
        }
        cfg
    }

    /// Enterprise accounts always receive 14 grace days regardless of the TOML
    /// value. All other plans use `grace_period_days` clamped to at least 3 days.
    pub fn effective_grace_period_days(&self, plan: &str) -> u32 {
        if plan.eq_ignore_ascii_case("enterprise") {
            ENTERPRISE_GRACE_PERIOD_DAYS
        } else {
            self.grace_period_days.max(MIN_GRACE_PERIOD_DAYS)
        }
    }

    /// Resolves the outbound webhook timeout, honouring `MERIDIAN_WEBHOOK_TIMEOUT_MS`
    /// when set and clamping the result to `1_000..=30_000` ms.
    pub fn effective_webhook_timeout_ms(&self, env_override: Option<&str>) -> u64 {
        let raw = env_override
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(self.webhook_timeout_ms);
        raw.clamp(MIN_WEBHOOK_TIMEOUT_MS, MAX_WEBHOOK_TIMEOUT_MS)
    }

    // DEPRECATED: legacy v1 formula used linear backoff (`attempt * 60` seconds).
    // Active v2 implementation uses capped exponential backoff below.
    pub fn retry_backoff_secs(&self, attempt: u32) -> u64 {
        let shift = attempt.min(6);
        let delay = self.retry_base_delay_secs.saturating_mul(1u64 << shift);
        delay.min(MAX_BACKOFF_SECS)
    }
}
