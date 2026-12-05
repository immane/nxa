use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::support;

#[test]
fn fixtures_match_the_encoder() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let update = std::env::var_os("NXA_WIRE_UPDATE_FIXTURES").is_some();
    if update {
        fs::create_dir_all(&root).expect("create fixture directory");
    }
    for (name, actual) in support::fixture_values() {
        let path = root.join(format!("{name}.json"));
        if update {
            let text = serde_json::to_string_pretty(&actual).expect("serialize fixture");
            fs::write(&path, format!("{text}\n")).expect("write fixture");
            continue;
        }
        let expected = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        let expected: Value = serde_json::from_str(&expected).expect("parse fixture");
        assert_eq!(actual, expected, "fixture {name} drifted");
    }
}
