#![no_main]

use fast_yaml_parallel::{Config, WorkerCount, Workers, parse_parallel_with_config};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &str| {
    let Ok(two) = WorkerCount::new(2) else {
        return;
    };
    // Threshold 0 forces chunk splitting even for tiny inputs.
    let config = Config::new()
        .with_workers(Workers::Fixed(two))
        .with_sequential_threshold(0);
    let parallel = parse_parallel_with_config(input, &config);
    let sequential = fast_yaml_core::Parser::parse_all(input);
    assert_eq!(
        parallel.is_ok(),
        sequential.is_ok(),
        "parallel and sequential parsing disagree on {input:?}"
    );
});
