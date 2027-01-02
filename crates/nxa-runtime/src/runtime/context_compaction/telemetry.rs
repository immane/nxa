use std::collections::HashMap;
use std::sync::Arc;

use nxa_core::{ProviderEvent, RunId, TurnId, UsageFinality};

use crate::runtime::streaming::publish_usage;
use crate::runtime::terminal::merge_final_usage;
use crate::runtime::{ActiveRun, Shared, StreamedPrefix};

/// Persists one bounded diagnostic record per provider invocation. Missing
/// usage fields stay explicit (`unknown`); heuristic request estimates are
/// labeled separately and never presented as provider token counts.
pub(crate) fn record_provider_usage_telemetry(
    shared: &Shared,
    run: &RunId,
    turn: &TurnId,
    purpose: nxa_core::ModelRequestPurpose,
    raw_estimate: Option<u64>,
    scale_millis: u64,
    events: &[ProviderEvent],
) {
    let mut last_final = None;
    let mut terminal = None;
    for event in events {
        match event {
            ProviderEvent::Usage(usage) if usage.finality() == UsageFinality::Final => {
                last_final = Some(*usage);
            }
            ProviderEvent::TurnFinished(finished) => {
                terminal = Some(merge_final_usage(last_final, finished.usage()));
            }
            _ => {}
        }
    }
    let usage = terminal.or(last_final);
    let display = |value: Option<u64>| {
        value.map_or_else(|| "unknown".to_owned(), |tokens| tokens.to_string())
    };
    let input = usage.and_then(|usage| usage.input_tokens());
    let output = usage.and_then(|usage| usage.output_tokens());
    let cache_read = usage.and_then(|usage| usage.cache_read_input_tokens());
    let cache_write = usage.and_then(|usage| usage.cache_write_input_tokens());
    let estimate = raw_estimate.map(|raw| raw.saturating_mul(scale_millis).div_ceil(1000));
    shared.diagnostic(format_args!(
        "nxa-runtime: provider usage telemetry run={} turn={} purpose={:?} input_tokens={} output_tokens={} cache_read_input_tokens={} cache_write_input_tokens={} provider_usage_measurement=provider_reported_or_unknown estimated_input_tokens={} estimate_scale_millis={scale_millis} estimate_measurement=heuristic_not_provider_usage",
        run.as_str(),
        turn.as_str(),
        purpose,
        display(input),
        display(output),
        display(cache_read),
        display(cache_write),
        display(estimate),
    ));
}
pub(crate) fn record_summary_usage(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    run: &RunId,
    events: &[ProviderEvent],
    prefix: &mut StreamedPrefix,
) {
    // Account usage before validation/fallback, including genuinely failed
    // summary requests. Provisional prefixes were already published live.
    let mut replay = prefix.usage_prefix.clone();
    for event in events {
        match event {
            ProviderEvent::Usage(usage) => {
                if usage.finality() == UsageFinality::Provisional
                    && let Some(index) = replay.iter().position(|seen| seen == usage)
                {
                    replay.remove(index);
                    continue;
                }
                publish_usage(
                    shared,
                    active,
                    run,
                    *usage,
                    &mut prefix.usage_updates,
                    usage.finality() == UsageFinality::Provisional,
                );
            }
            ProviderEvent::TurnFinished(finished) => {
                let usage = merge_final_usage(active.last_usage, finished.usage());
                publish_usage(shared, active, run, usage, &mut prefix.usage_updates, false);
            }
            _ => {}
        }
    }
}
pub(crate) fn summary_prefix_matches(events: &[ProviderEvent], prefix: &StreamedPrefix) -> bool {
    let mut texts = HashMap::<&str, String>::new();
    for event in events {
        if let ProviderEvent::TextDelta { item_key, text } = event {
            texts.entry(item_key).or_default().push_str(text);
        }
    }
    prefix.text.iter().all(|(key, text)| {
        texts
            .get(key.as_str())
            .is_some_and(|full| full.starts_with(text))
    }) && events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::Usage(usage) if usage.finality() == UsageFinality::Provisional => {
                Some(usage)
            }
            _ => None,
        })
        .take(prefix.usage_prefix.len())
        .eq(prefix.usage_prefix.iter())
}
