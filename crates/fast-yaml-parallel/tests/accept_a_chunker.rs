//! Acceptance (#821): parallel and sequential parsing agree on block scalars followed by `---`.

use fast_yaml_core::Parser;
use fast_yaml_parallel::{Config, Error, Workers, parse_parallel_with_config};

fn error_line(message: &str) -> Option<u32> {
    let rest = message.split_once("line ")?.1;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

#[test]
fn test_parse_parallel_matches_parse_all_around_block_scalar_markers() {
    let config = Config::new()
        .with_workers(Workers::try_from(2).unwrap())
        .with_sequential_threshold(0);
    let mut mismatches = Vec::new();
    for input in [
        ">3\r---",
        ">3\n---",
        ">3\r\n---",
        ">3\n\n---",
        "|2\n---\nb",
        "--- |2\n---\nb",
        "--- >3\r---\rb",
        "|2\n   \n---",
    ] {
        let sequential = Parser::parse_all(input);
        let parallel = parse_parallel_with_config(input, &config);
        let agree = match (&sequential, &parallel) {
            (Ok(expected), Ok(actual)) => expected == actual,
            (Err(expected), Err(Error::Parse { source, .. })) => {
                error_line(&expected.to_string()) == error_line(&source.to_string())
            }
            _ => false,
        };
        if !agree {
            mismatches.push(format!(
                "{input:?}: sequential {sequential:?}, parallel {parallel:?}"
            ));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
