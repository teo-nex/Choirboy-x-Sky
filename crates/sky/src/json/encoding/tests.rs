// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::*;

#[test]
fn nested_keys_preserve_provider_order_and_canonical_sort_is_stable() {
    let tree = JsonValue::Object(vec![
        (
            "z".into(),
            JsonValue::Object(vec![
                ("b".into(), JsonValue::Null),
                ("a".into(), JsonValue::Bool(true)),
            ]),
        ),
        ("a".into(), JsonValue::Bool(false)),
        ("a".into(), JsonValue::Null),
    ]);
    let mut wire = String::new();
    write_request(&tree, &mut wire);
    assert_eq!(wire, r#"{"z":{"b":null,"a":true},"a":false,"a":null}"#);
    assert_eq!(
        stringify(&tree),
        r#"{"a":false,"a":null,"z":{"a":true,"b":null}}"#
    );
    assert_eq!(encoded_len(&tree, wire.len(), 2), Some(wire.len()));
    assert_eq!(encoded_len(&tree, wire.len(), 1), None);
}
#[test]
fn every_ascii_byte_next_to_unicode_round_trips_at_exact_budget() {
    for ch in 0u8..=127 {
        let text = format!("я{}🦀", ch as char);
        let tree = JsonValue::String(text.clone());
        let encoded = stringify(&tree);
        let n = encoded.len();
        assert_eq!(crate::json::parse(&encoded).unwrap(), tree);
        assert_eq!(escaped_len(&text, n), Some(n));
        assert_eq!(escaped_len(&text, n - 1), None);
        assert_eq!(encoded_len(&tree, n, 0), Some(n));
    }
}
#[test]
fn containers_account_for_all_delimiters_and_keys() {
    for raw in [r#"[]"#, r#"{}"#, r#"[null,false,123,{"\"\n":["é",true]}]"#] {
        let tree = crate::json::parse(raw).unwrap();
        for budget in 0..=raw.len() + 1 {
            assert_eq!(
                encoded_len(&tree, budget, 64),
                (budget >= raw.len()).then_some(raw.len())
            );
        }
    }
}

#[test]
fn swar_escaped_len_and_escape_str_match_scalar_across_word_boundaries() {
    fn scalar_escaped_len(text: &str) -> usize {
        let mut total = 2 + text.len();
        for &b in text.as_bytes() {
            match b {
                b'"' | b'\\' | 8 | 9 | 10 | 12 | 13 => total += 1,
                0..=31 => total += 5,
                _ => {}
            }
        }
        total
    }

    // Test every ASCII byte at every offset 0..=15 across 8-byte SWAR boundaries.
    for offset in 0..=15 {
        let prefix = "a".repeat(offset);
        for b in 0u8..=127 {
            let text = format!("{prefix}{}🦀é{}", b as char, "z".repeat(15 - offset));
            let expected = scalar_escaped_len(&text);
            assert_eq!(escaped_len(&text, expected), Some(expected));
            assert_eq!(escaped_len(&text, expected - 1), None);
            let mut out = String::new();
            escape_str_into(&text, &mut out);
            assert_eq!(out.len(), expected);
            assert_eq!(crate::json::parse(&out).unwrap(), JsonValue::String(text));
        }
    }

    // Dense adjacent escapes (borrow/carry stress): 100% quotes, backslashes, controls.
    for pattern in [
        "\"\"\"\"\"\"\"\"\"\"\"\"\"\"\"\"",
        "\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\",
        "\x00\x01\x02\x08\t\n\x0c\r\x1f\"\\a",
        "\"\\\n\"\\\n\"\\\n\"\\\n\"\\\n",
        "aaaaaaa\"aaaaaaa\\aaaaaaa\naaaaaaa\x00",
    ] {
        let expected = scalar_escaped_len(pattern);
        assert_eq!(escaped_len(pattern, expected), Some(expected));
        assert_eq!(escaped_len(pattern, expected - 1), None);
        let mut out = String::new();
        escape_str_into(pattern, &mut out);
        assert_eq!(out.len(), expected);
        assert_eq!(
            crate::json::parse(&out).unwrap(),
            JsonValue::String(pattern.into())
        );
    }
}

#[test]
fn bounded_stringify_matches_stringify_and_escaped_len_at_exact_limits() {
    let obj = JsonValue::Object(vec![
        (
            "z".into(),
            JsonValue::String("line1\n\"q\"\\s\x00🦀".into()),
        ),
        ("text".into(), JsonValue::String("hello \"world\"\n".into())),
        ("a".into(), JsonValue::Number("42".into())),
        (
            "nested".into(),
            JsonValue::Array(vec![JsonValue::Null, JsonValue::Bool(false)]),
        ),
    ]);
    let expected_str = stringify(&obj);
    let expected_outer = escaped_len(&expected_str, usize::MAX).unwrap();

    let EncodedString {
        serialized: got_str,
        escaped_len: got_outer,
        field_span: span,
    } = stringify_as_escaped_string_bounded(&obj, Some("text"), expected_outer, 64).unwrap();
    assert_eq!(got_str, expected_str);
    assert_eq!(got_outer, expected_outer);
    let (start, end) = span.unwrap();
    assert_eq!(&got_str[start..end], r#""hello \"world\"\n""#);
    assert!(
        stringify_as_escaped_string_bounded(&obj, Some("text"), expected_outer - 1, 64).is_none()
    );

    // Duplicate top-level key suppresses span so callers fall back safely.
    let dup = JsonValue::Object(vec![
        ("text".into(), JsonValue::String("first".into())),
        ("text".into(), JsonValue::String("second".into())),
    ]);
    let EncodedString {
        field_span: dup_span,
        ..
    } = stringify_as_escaped_string_bounded(&dup, Some("text"), 4096, 64).unwrap();
    assert!(dup_span.is_none());

    // Depth boundary parity with `encoded_len`: empty containers at depth_left == 0 succeed,
    // non-empty containers at depth_left == 0 fail.
    assert!(stringify_as_escaped_string_bounded(&JsonValue::Array(vec![]), None, 64, 0).is_some());
    assert!(
        stringify_as_escaped_string_bounded(&JsonValue::Array(vec![JsonValue::Null]), None, 64, 0)
            .is_none()
    );
    assert!(
        stringify_as_escaped_string_bounded(&JsonValue::Object(vec![]), Some("text"), 64, 0)
            .is_some()
    );

    // Even a synthetic malformed Number lexeme accounts for exact outer escapes.
    let weird_num = JsonValue::Number("1\"2\\3".into());
    let weird_expected = escaped_len(&stringify(&weird_num), usize::MAX).unwrap();
    let EncodedString {
        escaped_len: weird_outer,
        ..
    } = stringify_as_escaped_string_bounded(&weird_num, None, weird_expected, 64).unwrap();
    assert_eq!(weird_outer, weird_expected);
}

#[test]
fn size_estimate_obeys_depth_for_mixed_containers() {
    let value = JsonValue::Array(vec![JsonValue::Object(vec![("a".into(), JsonValue::Null)])]);
    assert_eq!(min_encoded_len(&value, 1), None);
    assert_eq!(min_encoded_len(&value, 2), Some(stringify(&value).len()));
}

#[test]
fn field_span_is_scoped_to_the_root_object() {
    let nested = JsonValue::Object(vec![
        ("text".into(), JsonValue::Null),
        ("text".into(), JsonValue::Bool(true)),
    ]);
    let mut fields = vec![
        ("text".into(), JsonValue::String("🦀".into())),
        ("z".into(), nested),
    ];
    for _ in 0..2 {
        let root = JsonValue::Object(fields.clone());
        let encoded = stringify_as_escaped_string_bounded(&root, Some("text"), 512, 2).unwrap();
        let (start, end) = encoded.field_span.unwrap();
        assert_eq!(&encoded.serialized[start..end], r#""🦀""#);
        assert_eq!(encoded.serialized, stringify(&root));
        fields.reverse();
    }
    fields.push(("z".into(), JsonValue::Null));
    let root = JsonValue::Object(fields);
    let encoded = stringify_as_escaped_string_bounded(&root, Some("text"), 512, 2).unwrap();
    assert_eq!(encoded.field_span, None);
    assert_eq!(encoded.serialized, stringify(&root));
}
