use super::UserConfig;

#[test]
fn image_references_round_trip_and_validate() {
    let mut config = UserConfig::default_config();
    config
        .set_container_images(Some("gateway:dev".into()), Some("workload:stable".into()))
        .unwrap();
    let restored = UserConfig::from_json(&config.to_json()).unwrap();
    assert_eq!(restored.gateway_image(), Some("gateway:dev"));
    assert_eq!(restored.workload_image(), Some("workload:stable"));
    assert!(config.set_container_images(Some(" ".into()), None).is_err());
    assert!(UserConfig::from_json(r#"{"revision":2,"container_images":{"gateway":4}}"#).is_err());
}

#[test]
fn reasoning_visibility_is_opt_in_and_round_trips() {
    let mut config = UserConfig::default_config();
    assert!(!config.show_reasoning());
    assert!(!config.to_json().contains("show_reasoning"));
    config.set_show_reasoning(true);
    let encoded = config.to_json();
    assert!(encoded.contains(r#""show_reasoning":true"#));
    assert!(UserConfig::from_json(&encoded).unwrap().show_reasoning());
    assert!(UserConfig::from_json(r#"{"revision":2,"show_reasoning":"yes"}"#).is_err());
}
