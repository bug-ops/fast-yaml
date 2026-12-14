//! Values under a key named like `serde_json`'s number channel, of every JSON kind (#823).

use fast_yaml_cli::convert::json_to_yaml;

const TOKEN: &str = "$serde_json::private::Number";

#[test]
fn the_value_of_a_number_token_key_keeps_its_kind() {
    for value in [
        "null",
        "true",
        "-5",
        "5",
        "18446744073709551615",
        "1.5",
        r#""x\ny""#,
        "[1.5,2]",
        r#"{"a":1}"#,
    ] {
        let plain = json_to_yaml(&format!(r#"{{"k":{value}}}"#)).unwrap();
        let token = json_to_yaml(&format!(r#"{{"{TOKEN}":{value}}}"#)).unwrap();
        let token = [
            format!("'{TOKEN}'"),
            format!("\"{TOKEN}\""),
            TOKEN.to_owned(),
        ]
        .iter()
        .fold(token, |yaml, spelling| yaml.replace(spelling, "k"));
        assert_eq!(token, plain);
    }
}
