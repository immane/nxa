//! Built-in direct providers shared by the web and terminal clients.
use crate::{ConfigError, CredentialRef, ModelEntry, ProtocolKind, UserConfig};

#[derive(Clone, Copy)]
pub struct ProviderPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub endpoint: &'static str,
    pub protocol: ProtocolKind,
    pub env: Option<&'static str>,
    pub recommended: &'static [&'static str],
}

/// Runtime-only selection. Neither '@' nor '/' is valid in a saved config ID.
/// Keep this out of the editable presets: Free never accepts a credential.
pub const FREE: ProviderPreset = ProviderPreset {
    id: "@free",
    name: "Free (Auto)",
    endpoint: "https://vireonix.ai/v1",
    protocol: ProtocolKind::ChatCompletions,
    env: None,
    recommended: &["auto"],
};

/// Public model-metadata catalog used only for context-window discovery.
pub const METADATA_CATALOG_ENDPOINT: &str = "https://models.dev";

pub const FREE_SOURCES: &[ProviderPreset] = &[
    ProviderPreset {
        name: "Kilo",
        endpoint: "https://ai-gateway.kilo.ai/api/v1",
        recommended: &["kilo-auto/free"],
        ..FREE
    },
    ProviderPreset {
        name: "Vireonix",
        ..FREE
    },
    ProviderPreset {
        name: "OVHcloud",
        endpoint: "https://oai.endpoints.kepler.ai.cloud.ovh.net/v1",
        recommended: &[
            "Qwen3.6-27B",
            "Qwen3.5-397B-A17B",
            "gpt-oss-120b",
            "gpt-oss-20b",
            "Qwen3.5-9B",
        ],
        ..FREE
    },
];

/// Every browser-direct HTTPS origin needed by built-in provider presets.
///
/// Native nxa still uses these endpoints directly; the WebVM manifest consumes
/// this list so browser allowlists cannot drift from the provider definitions.
#[must_use]
pub fn provider_bridge_origins() -> Vec<&'static str> {
    fn origin(endpoint: &'static str) -> Option<&'static str> {
        let rest = endpoint.strip_prefix("https://")?;
        let authority = rest.split('/').next()?;
        if authority.is_empty() {
            return None;
        }
        Some(&endpoint[.."https://".len() + authority.len()])
    }

    let mut origins = Vec::new();
    for preset in std::iter::once(&FREE).chain(FREE_SOURCES).chain(PRESETS) {
        if let Some(origin) = origin(preset.endpoint) {
            origins.push(origin);
        }
    }
    if let Some(origin) = origin(METADATA_CATALOG_ENDPOINT) {
        origins.push(origin);
    }
    origins.sort_unstable();
    origins.dedup();
    origins
}

/// Only reviewed chat models may cross the anonymous inference boundary.
pub fn free_model(id: &str) -> Option<(ProviderPreset, &str)> {
    let (source, name) = id.strip_prefix("free/")?.split_once('/')?;
    FREE_SOURCES
        .iter()
        .find(|p| p.name == source && p.recommended.contains(&name))
        .map(|preset| (*preset, name))
}

pub const PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        id: "deepseek",
        name: "DeepSeek",
        endpoint: "https://api.deepseek.com",
        protocol: ProtocolKind::ChatCompletions,
        env: Some("DEEPSEEK_API_KEY"),
        // Current catalog IDs; legacy deepseek-chat and deepseek-v4-flash are retired aliases.
        recommended: &["deepseek-flash", "deepseek-v4-pro"],
    },
    ProviderPreset {
        id: "opencode-go",
        name: "OpenCode Go",
        endpoint: "https://opencode.ai/inference/go/openai/v1",
        protocol: ProtocolKind::ChatCompletions,
        env: Some("OPENCODE_API_KEY"),
        recommended: &["glm-5", "kimi-k2.5", "minimax-m2.5", "glm-4.7"],
    },
    ProviderPreset {
        id: "openai",
        name: "OpenAI",
        endpoint: "https://api.openai.com/v1",
        protocol: ProtocolKind::ChatCompletions,
        env: Some("OPENAI_API_KEY"),
        recommended: &["gpt-5-mini", "gpt-4.1", "gpt-4.1-mini", "gpt-4o"],
    },
    ProviderPreset {
        id: "anthropic",
        name: "Anthropic",
        endpoint: "https://api.anthropic.com",
        protocol: ProtocolKind::AnthropicMessages,
        env: Some("ANTHROPIC_API_KEY"),
        recommended: &[
            "claude-sonnet-4-6",
            "claude-sonnet-4-5-20250929",
            "claude-sonnet-4-20250514",
        ],
    },
    ProviderPreset {
        id: "openrouter",
        name: "OpenRouter",
        endpoint: "https://openrouter.ai/api/v1",
        protocol: ProtocolKind::ChatCompletions,
        env: Some("OPENROUTER_API_KEY"),
        recommended: &[
            "anthropic/claude-sonnet-4.6",
            "openai/gpt-5-mini",
            "deepseek/deepseek-chat",
        ],
    },
    ProviderPreset {
        id: "ollama",
        name: "Ollama",
        endpoint: "http://127.0.0.1:11434/v1",
        protocol: ProtocolKind::ChatCompletions,
        env: None,
        recommended: &["qwen3-coder:latest", "qwen2.5-coder:latest"],
    },
];

pub fn provider_preset(id: &str) -> Option<ProviderPreset> {
    PRESETS.iter().find(|p| p.id == id).copied()
}

impl ProviderPreset {
    pub fn provider_id(&self, config: &UserConfig) -> String {
        available_id(self.id, |id| {
            config.providers().iter().any(|p| {
                p.id == id
                    || matches!(&p.credential, CredentialRef::Stored { provider } if provider == id)
            })
        })
    }

    pub fn preferred<'a>(&self, models: &'a [String]) -> Option<&'a str> {
        self.recommended
            .iter()
            .find_map(|name| models.iter().find(|m| m == name))
            .or_else(|| match models {
                [only] if self.env.is_none() => Some(only),
                _ => None,
            })
            .map(String::as_str)
    }
}

/// Add a selectable entry for a provider's default vendor model, preserving
/// the vendor spelling even when the local ID needs sanitizing or a suffix.
pub fn add_default_model(config: &mut UserConfig, provider: &str) -> Result<String, ConfigError> {
    let profile = config
        .provider(provider)
        .ok_or_else(|| crate::store::invalid("provider is unknown"))?;
    let id = available_id(&profile.default_model, |id| config.model(id).is_some());
    config.add_model(ModelEntry::new(&id, provider, &profile.default_model)?)?;
    Ok(id)
}

pub fn available_id(name: &str, occupied: impl Fn(&str) -> bool) -> String {
    let base: String = name
        .chars()
        .take(56)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let base = base.trim_matches('-');
    let base = if base.is_empty() { "model" } else { base };
    if !occupied(base) {
        return base.to_owned();
    }
    (2..)
        .map(|suffix| format!("{base}-{suffix}"))
        .find(|id| !occupied(id))
        .expect("configuration capacity bounds the occupied IDs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_bridge_origins_match_every_builtin_https_endpoint() {
        let origins = provider_bridge_origins();
        for preset in std::iter::once(&FREE).chain(FREE_SOURCES).chain(PRESETS) {
            if let Some(rest) = preset.endpoint.strip_prefix("https://") {
                let authority = rest.split('/').next().unwrap();
                let expected = format!("https://{authority}");
                assert!(
                    origins.contains(&expected.as_str()),
                    "missing origin for {}",
                    preset.name
                );
            }
        }
        assert!(origins.contains(&"https://ai-gateway.kilo.ai"));
        assert!(origins.contains(&"https://models.dev"));
        assert!(!origins.iter().any(|origin| origin.contains("127.0.0.1")));
        assert!(origins.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn kilo_free_model_is_reviewed_and_available_by_route() {
        let (preset, model) = free_model("free/Kilo/kilo-auto/free").unwrap();
        assert_eq!(preset.name, "Kilo");
        assert_eq!(model, "kilo-auto/free");
        assert_eq!(preset.endpoint, "https://ai-gateway.kilo.ai/api/v1");
        assert!(free_model("free/Kilo/auto").is_none());
    }

    #[test]
    fn only_auto_select_known_remote_models_or_the_only_local_model() {
        let deepseek = provider_preset("deepseek").unwrap();
        let ollama = provider_preset("ollama").unwrap();
        let mut catalog = vec!["unrelated".to_owned()];
        assert_eq!(deepseek.preferred(&catalog), None);
        assert_eq!(ollama.preferred(&catalog), Some("unrelated"));
        catalog.extend(["deepseek-chat".to_owned(), "deepseek-v4-flash".to_owned()]);
        assert_eq!(deepseek.preferred(&catalog), None);
        assert_eq!(ollama.preferred(&catalog), None);
        catalog.extend(["deepseek-v4-pro".to_owned(), "deepseek-flash".to_owned()]);
        assert_eq!(deepseek.preferred(&catalog), Some("deepseek-flash"));
    }
}
