use super::*;

#[test]
fn free_pins_the_origin_and_never_resolves_credentials() {
    for id in [
        "auto",
        "free/Vireonix/paid",
        "free/example.org/auto",
        "free/OVHcloud/Qwen3.6-27B",
        "free/Kilo/auto",
    ] {
        assert!(OpenAiProvider::free(id).is_err());
    }
    let adapter = OpenAiProvider::free("free/Vireonix/auto")
        .unwrap()
        .with_resolved_credential("must-not-leave-host");
    assert!(adapter.use_tls);
    assert_eq!(adapter.host, "vireonix.ai");
    assert_eq!(adapter.model(), "auto");
    assert!(adapter.resolved_credential().is_none());
    assert!(adapter.list_models("must-not-leave-host").is_err());
    let kilo = OpenAiProvider::free("free/Kilo/kilo-auto/free").unwrap();
    assert_eq!(kilo.host, "ai-gateway.kilo.ai");
    assert_eq!(kilo.model(), "kilo-auto/free");
    assert!(kilo.resolved_credential().is_none());
}

#[test]
fn saved_keys_allow_verified_https_and_literal_loopback_only() {
    for (endpoint, allowed) in [
        ("https://example.invalid/v1", true),
        ("http://127.0.0.1:11434/v1", true),
        ("http://[::1]:11434/v1", true),
        ("http://localhost:11434/v1", false),
        ("http://192.0.2.4/v1", false),
    ] {
        let adapter = OpenAiProvider::new_for_protocol(
            endpoint,
            CredentialRef::stored("synthetic").unwrap(),
            "fixture",
            ProtocolKind::ChatCompletions,
        )
        .unwrap();
        assert_eq!(adapter.allows_saved_key(), allowed, "{endpoint}");
    }
}
