#![no_main]

use fast_yaml_core::limits::{Indent, MaxDepth, ParseLimits};
use fast_yaml_core::{Emitter, EmitterConfig, Layout, Parser};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let [flags, indent, depth, rest @ ..] = data else {
        return;
    };
    let Ok(input) = std::str::from_utf8(rest) else {
        return;
    };
    let mut config = EmitterConfig::new()
        .with_layout(if flags & 1 == 0 {
            Layout::Block
        } else {
            Layout::Flow
        })
        .with_explicit_start(flags & 2 != 0)
        .with_multiline_strings(flags & 4 != 0)
        .with_parse_limits(ParseLimits::default());
    if let Ok(indent) = Indent::new(usize::from(*indent % 16)) {
        config = config.with_indent(indent);
    }
    if flags & 8 != 0
        && let Ok(max_depth) = MaxDepth::new(usize::from(*depth))
    {
        config = config.with_max_emit_depth(max_depth);
    }
    if let Ok(formatted) = Emitter::format_with_config(input, &config) {
        assert!(
            Parser::parse_all(&formatted).is_ok(),
            "formatter output does not parse: {formatted:?}"
        );
    }
});
