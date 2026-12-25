//! Provider-independent context configuration. These values describe policy;
//! they do not imply that token counting or automatic compaction is available.

use crate::{AgentError, ErrorCategory, RetryGuidance};

/// Requested history-reduction method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextCompactionStrategy {
    /// Replace eligible completed history with a bounded derived summary.
    Summarize,
    /// Remove eligible completed history without generating a summary.
    Truncate,
}

/// Validated thresholds, expressed as whole percentages of the context window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextManagementPolicy {
    trigger_percent: u8,
    target_percent: u8,
    strategy: ContextCompactionStrategy,
}

/// Safety margin subtracted from the model window when the percentage trigger
/// would otherwise approach the generation-reserve boundary. Small windows
/// scale this down so they are not immediately over budget.
pub const COMPACTION_SAFETY_HEADROOM_TOKENS: u64 = 8_192;
/// Generous bytes-per-token allowance for the hard request-size memory guard.
/// Known large windows scale the guard above the fixed 1 MiB floor so a large
/// token window is not compacted prematurely by a byte count alone.
pub const REQUEST_BYTES_PER_TOKEN: usize = 4;

impl Default for ContextManagementPolicy {
    fn default() -> Self {
        Self {
            trigger_percent: 80,
            target_percent: 10,
            strategy: ContextCompactionStrategy::Summarize,
        }
    }
}

impl ContextManagementPolicy {
    /// Requires `0 < target < trigger < 100`. Targets are best-effort:
    /// required instructions and execution evidence must never be discarded.
    pub fn new(
        trigger_percent: u8,
        target_percent: u8,
        strategy: ContextCompactionStrategy,
    ) -> Result<Self, AgentError> {
        if target_percent == 0 || target_percent >= trigger_percent || trigger_percent >= 100 {
            return Err(invalid("context management thresholds are invalid"));
        }
        Ok(Self {
            trigger_percent,
            target_percent,
            strategy,
        })
    }

    /// Input occupancy percentage at which reduction is requested.
    #[must_use]
    pub fn trigger_percent(self) -> u8 {
        self.trigger_percent
    }

    /// Desired occupancy after reduction, subordinate to safety requirements.
    #[must_use]
    pub fn target_percent(self) -> u8 {
        self.target_percent
    }

    /// Requested reduction method, not a report of execution support.
    #[must_use]
    pub fn strategy(self) -> ContextCompactionStrategy {
        self.strategy
    }
}

/// Provenance of a context window value, not of token usage measurements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextWindowSource {
    /// User-supplied limit.
    Configured,
    /// Limit reported by the serving provider.
    ProviderReported,
    /// Model metadata; not proof of the serving instance's active window.
    ModelMetadata,
}

/// Nonzero token window with explicit provenance. Unknown windows use `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextWindow {
    tokens: u32,
    source: ContextWindowSource,
}

impl ContextWindow {
    /// Builds a known window without inferring anything from model names.
    pub fn new(tokens: u32, source: ContextWindowSource) -> Result<Self, AgentError> {
        if tokens == 0 {
            return Err(invalid("context window must be positive"));
        }
        Ok(Self { tokens, source })
    }

    /// Window size in tokens, including input and generated output.
    #[must_use]
    pub fn tokens(self) -> u32 {
        self.tokens
    }

    /// Origin of this window value.
    #[must_use]
    pub fn source(self) -> ContextWindowSource {
        self.source
    }
}

/// Immutable per-run settings. Discovery, counting, and execution are separate
/// capabilities; carrying these settings must not claim compaction occurred.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContextManagementSettings {
    /// Requested thresholds and method.
    pub policy: ContextManagementPolicy,
    /// Known window, or `None` when no limit has been established.
    pub window: Option<ContextWindow>,
    /// Optional task-generation cap; omission preserves provider defaults.
    pub max_output_tokens: Option<u32>,
    /// Opt-in background pre-summary. Unused held summaries still consume
    /// provider tokens and may affect prompt-cache behavior.
    pub background_summary: bool,
}

impl ContextManagementSettings {
    /// Rejects zero caps and caps that leave no input space in a known window.
    pub fn validate(&self) -> Result<(), AgentError> {
        if let Some(cap) = self.max_output_tokens {
            if cap == 0 {
                return Err(invalid("max output tokens must be positive"));
            }
            if self.window.is_some_and(|window| cap >= window.tokens()) {
                return Err(invalid(
                    "max output tokens must be smaller than context window",
                ));
            }
        }
        Ok(())
    }

    /// Reserves at least the legacy headroom and any explicit generation cap.
    #[must_use]
    pub fn output_reserve_tokens(&self, window: u64) -> u64 {
        (window / 4)
            .clamp(1, 65_536)
            .max(u64::from(self.max_output_tokens.unwrap_or(0)))
    }

    /// Effective request-size memory guard. The fixed 1 MiB ceiling remains
    /// the floor for unknown or small windows; known large windows scale it
    /// proportionally so a high token trigger can actually be reached.
    #[must_use]
    pub fn max_conversation_bytes(&self) -> usize {
        let scaled = self.window.map_or(0, |window| {
            usize::try_from(window.tokens())
                .unwrap_or(usize::MAX)
                .saturating_mul(REQUEST_BYTES_PER_TOKEN)
        });
        crate::provider::MAX_CONVERSATION_BYTES.max(scaled)
    }

    /// Small-window-scaled tokenization safety margin.
    #[must_use]
    pub fn compaction_safety_headroom_tokens(&self, window: u64) -> u64 {
        COMPACTION_SAFETY_HEADROOM_TOKENS.min(window / 16)
    }

    /// Effective token trigger for a known model window:
    /// `min(floor(window * trigger_percent / 100), window - reserve - headroom)`.
    #[must_use]
    pub fn compaction_trigger_tokens(&self, window: u64) -> u64 {
        let percent = window.saturating_mul(u64::from(self.policy.trigger_percent())) / 100;
        let bounded = window
            .saturating_sub(self.output_reserve_tokens(window))
            .saturating_sub(self.compaction_safety_headroom_tokens(window));
        percent.min(bounded)
    }
}

fn invalid(message: &'static str) -> AgentError {
    AgentError::new(
        ErrorCategory::InvalidInput,
        message,
        RetryGuidance::DoNotRetry,
    )
    .expect("static context diagnostic is safe")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_do_not_invent_a_window() {
        let settings = ContextManagementSettings::default();
        assert_eq!(settings.window, None);
        assert_eq!(settings.max_output_tokens, None);
        assert_eq!(settings.policy.trigger_percent(), 80);
        assert_eq!(settings.policy.target_percent(), 10);
        assert_eq!(
            settings.policy.strategy(),
            ContextCompactionStrategy::Summarize
        );
    }

    #[test]
    fn known_window_trigger_uses_tokens_and_headroom_not_a_fixed_byte_ceiling() {
        let mut settings = ContextManagementSettings::default();
        assert_eq!(settings.compaction_trigger_tokens(131_072), 90_112);
        assert_eq!(settings.compaction_trigger_tokens(1_000_000), 800_000);
        assert_eq!(
            settings.max_conversation_bytes(),
            crate::provider::MAX_CONVERSATION_BYTES
        );
        settings.window =
            Some(ContextWindow::new(1_000_000, ContextWindowSource::Configured).unwrap());
        assert_eq!(settings.max_conversation_bytes(), 4_000_000);
        settings.max_output_tokens = Some(32_768);
        assert_eq!(settings.compaction_trigger_tokens(131_072), 90_112);
        settings.window =
            Some(ContextWindow::new(65_536, ContextWindowSource::Configured).unwrap());
        assert_eq!(
            settings.compaction_safety_headroom_tokens(65_536),
            4_096,
            "safety headroom scales down for smaller windows"
        );
    }

    #[test]
    fn output_reserve_preserves_defaults_and_covers_explicit_cap() {
        let mut settings = ContextManagementSettings::default();
        for (window, reserve) in [
            (0, 1),
            (3, 1),
            (32_768, 8_192),
            (65_536, 16_384),
            (131_072, 32_768),
            (262_144, 65_536),
            (1_000_000, 65_536),
        ] {
            assert_eq!(settings.output_reserve_tokens(window), reserve);
        }
        settings.max_output_tokens = Some(100_000);
        assert_eq!(settings.output_reserve_tokens(1_000_000), 100_000);
        settings.max_output_tokens = Some(1);
        assert_eq!(settings.output_reserve_tokens(131_072), 32_768);
    }

    #[test]
    fn output_cap_validation_requires_positive_cap_below_known_window() {
        let mut settings = ContextManagementSettings::default();
        assert!(settings.validate().is_ok());
        settings.max_output_tokens = Some(0);
        assert!(settings.validate().is_err());
        settings.max_output_tokens = Some(u32::MAX);
        assert!(
            settings.validate().is_ok(),
            "unknown windows impose no limit"
        );
        settings.window =
            Some(ContextWindow::new(65_536, ContextWindowSource::Configured).unwrap());
        for cap in [65_536, 65_537, u32::MAX] {
            settings.max_output_tokens = Some(cap);
            assert!(settings.validate().is_err());
        }
        settings.max_output_tokens = Some(32_768);
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn thresholds_are_ordered_and_support_five_percent() {
        for (trigger, target) in [(0, 0), (65, 0), (65, 65), (65, 66), (100, 5), (255, 5)] {
            assert!(
                ContextManagementPolicy::new(trigger, target, ContextCompactionStrategy::Summarize)
                    .is_err()
            );
        }
        let policy =
            ContextManagementPolicy::new(65, 5, ContextCompactionStrategy::Truncate).unwrap();
        assert_eq!(policy.target_percent(), 5);
        assert_eq!(policy.strategy(), ContextCompactionStrategy::Truncate);
    }

    #[test]
    fn window_retains_provenance_and_rejects_zero() {
        assert!(ContextWindow::new(0, ContextWindowSource::Configured).is_err());
        for source in [
            ContextWindowSource::Configured,
            ContextWindowSource::ProviderReported,
            ContextWindowSource::ModelMetadata,
        ] {
            let window = ContextWindow::new(94_208, source).unwrap();
            assert_eq!(window.tokens(), 94_208);
            assert_eq!(window.source(), source);
        }
    }
}
