#![no_main]

use fast_yaml_cli::convert::json_to_yaml;
use fast_yaml_core::Parser;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &str| {
    if let Ok(yaml) = json_to_yaml(input) {
        assert!(
            Parser::parse_all(&yaml).is_ok(),
            "converted output does not parse: {yaml:?}"
        );
    }
});
