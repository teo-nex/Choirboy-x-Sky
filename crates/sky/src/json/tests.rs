// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::*;

#[test]
fn parse_object_duplicate_key_enforced_across_linear_and_hashset_threshold() {
    for count in [1, 15, 16, 17, 32] {
        let fields: Vec<String> = (0..count).map(|i| format!(r#""k{i}":{i}"#)).collect();
        let valid = format!("{{{}}}", fields.join(","));
        let parsed = parse(&valid).unwrap();
        assert_eq!(parsed.as_object().unwrap().len(), count);

        for dup_pos in [0, count - 1] {
            let dup = format!("{{{},\"k{dup_pos}\":999}}", fields.join(","));
            let err = parse(&dup).unwrap_err();
            assert!(
                err.contains(&format!("duplicate key 'k{dup_pos}'")),
                "count={count} dup_pos={dup_pos} err={err}"
            );
        }
    }
}

#[test]
fn parse_string_handles_swar_boundaries_escapes_utf8_and_errors() {
    for pad in 0..=24 {
        let plain = format!("{}é🦀{}", "x".repeat(pad), "y".repeat(24 - pad));
        let wire = stringify(&JsonValue::String(plain.clone()));
        assert_eq!(parse(&wire).unwrap(), JsonValue::String(plain));

        let escaped = format!(
            "{}\"quoted\"\\slash\n\t\x00é🦀{}",
            "a".repeat(pad),
            "b".repeat(24 - pad)
        );
        let wire = stringify(&JsonValue::String(escaped.clone()));
        assert_eq!(parse(&wire).unwrap(), JsonValue::String(escaped));
    }

    for pad in 0..=9 {
        let bad = format!("\"{}\x07tail\"", "a".repeat(pad));
        assert!(
            parse(&bad)
                .unwrap_err()
                .contains("unescaped control character 07")
        );
    }
    assert!(
        parse("\"unterminated_string_over_eight_bytes")
            .unwrap_err()
            .contains("unterminated")
    );
    assert!(
        parse("\"escaped\\n_unterminated_over_eight_bytes")
            .unwrap_err()
            .contains("unterminated")
    );
}

#[test]
fn encrypted_event_allowance_is_bounded_and_excludes_ordinary_fields() {
    let event = |opaque: &str, content: &str| {
        format!(
            r#"{{"choices":[{{"delta":{{"content":"{content}","reasoning_details":[{{"type":"reasoning.encrypted","data":"{opaque}"}}]}}}}]}}"#
        )
    };
    let overhead = event("", "").len();
    let opaque = "a".repeat(crate::sse::MAX_MODEL_EVENT_BYTES - overhead);
    let at_limit = event(&opaque, "");
    assert!(parse_model_event(&at_limit).is_ok());
    assert!(parse(&at_limit).is_err());
    assert!(parse_model_event(&event(&opaque, "x")).is_err());
    let ordinary = "b".repeat(MAX_JSON_BYTES - overhead);
    assert!(parse_model_event(&event("abc", &ordinary)).is_ok());
    assert!(parse_model_event(&event("abc", &(ordinary + "x"))).is_err());
    assert!(
        parse_model_event(&at_limit.replace("reasoning.encrypted", "reasoning.plaintext")).is_err()
    );
}

#[test]
fn control_capacity_does_not_expand_model_json_budget() {
    let large = format!("\"{}\"", "a".repeat(MAX_JSON_BYTES));
    assert!(parse(&large).is_err());
    assert!(parse_control(&large).is_ok());
    let oversized = format!("\"{}\"", "a".repeat(MAX_CONTROL_JSON_BYTES));
    assert!(parse_control(&oversized).is_err());
}

#[test]
fn test_valid_json() {
    let json = r#"{"name": "sky", "version": 1, "nested": {"ok": true, "list": [1, 2, 3]}}"#;
    let parsed = parse(json).expect("should parse valid JSON");
    assert_eq!(parsed.get("name").and_then(|v| v.as_str()), Some("sky"));
    assert_eq!(parsed.get("version").and_then(|v| v.as_i64()), Some(1));
}

#[test]
fn test_malformed_json() {
    assert!(parse(r#"{"name": "sky""#).is_err());
    assert!(parse(r#"[1, 2,]"#).is_err());
    assert!(parse(r#"{"a": 01}"#).is_err());
    assert!(parse(r#"true unexpected"#).is_err());
}

#[test]
fn test_duplicate_keys() {
    let json = r#"{"a": 1, "b": 2, "a": 3}"#;
    let err = parse(json).unwrap_err();
    assert!(err.contains("duplicate key 'a'"));
}

#[test]
fn test_surrogates() {
    // Valid surrogate pair for smiley face U+1F600
    let valid = r#"{"emoji": "\uD83D\uDE00"}"#;
    let parsed = parse(valid).expect("surrogate pair should parse");
    assert_eq!(parsed.get("emoji").and_then(|v| v.as_str()), Some("😀"));

    // Lone high surrogate
    let lone_high = r#"{"bad": "\uD800"}"#;
    assert!(parse(lone_high).is_err());

    // Lone low surrogate
    let lone_low = r#"{"bad": "\uDC00"}"#;
    assert!(parse(lone_low).is_err());
}

#[test]
fn test_recursion_depth_limit() {
    // Construct deeply nested arrays > 64
    let mut deep = String::new();
    for _ in 0..70 {
        deep.push('[');
    }
    for _ in 0..70 {
        deep.push(']');
    }
    let err = parse(&deep).unwrap_err();
    assert!(err.contains("depth"));
}

#[test]
fn test_stringify_nested_ordering() {
    let val = JsonValue::Object(vec![
        (
            "z".to_string(),
            JsonValue::Object(vec![
                ("b".to_string(), JsonValue::Bool(false)),
                ("a".to_string(), JsonValue::Bool(true)),
            ]),
        ),
        (
            "a".to_string(),
            JsonValue::Array(vec![JsonValue::Object(vec![
                ("y".to_string(), JsonValue::Number("2".to_string())),
                ("x".to_string(), JsonValue::Number("1".to_string())),
            ])]),
        ),
    ]);
    assert_eq!(
        stringify(&val),
        r#"{"a":[{"x":1,"y":2}],"z":{"a":true,"b":false}}"#
    );
}

#[test]
fn parses_literal_utf8_across_escape_boundaries() {
    assert_eq!(
        parse(r#""До\u0020🌍\\後\"конец""#).unwrap(),
        JsonValue::String("До 🌍\\後\"конец".into()),
    );
    assert!(
        parse("\"до\nпосле\"")
            .unwrap_err()
            .contains("unescaped control")
    );
}

#[test]
fn test_stringify_unicode_and_controls() {
    // Unicode UTF-8 literal, slash literal, C1 literal U+0085
    let s = "Hello / 世界 🌍 \u{0085}";
    let val = JsonValue::String(s.to_string());
    assert_eq!(stringify(&val), format!("\"{}\"", s));

    // Short escapes: \b, \t, \n, \f, \r, \", \\
    let controls_short =
        JsonValue::String("quote: \" backslash: \\ b:\x08 t:\t n:\n f:\x0C r:\r".to_string());
    assert_eq!(
        stringify(&controls_short),
        r#""quote: \" backslash: \\ b:\b t:\t n:\n f:\f r:\r""#
    );

    // Remaining C0 lowerhex \u00xx
    let c0 = JsonValue::String("\x00\x01\x1b\x1f".to_string());
    assert_eq!(stringify(&c0), r#""\u0000\u0001\u001b\u001f""#);
}

#[test]
fn test_stringify_raw_numbers_and_arrays() {
    let val = JsonValue::Array(vec![
        JsonValue::Number("1.000".to_string()),
        JsonValue::Number("-0".to_string()),
        JsonValue::Number("1e+10".to_string()),
        JsonValue::Number("99999999999999999999999999999999".to_string()),
        JsonValue::Null,
    ]);
    assert_eq!(
        stringify(&val),
        r#"[1.000,-0,1e+10,99999999999999999999999999999999,null]"#
    );
}
