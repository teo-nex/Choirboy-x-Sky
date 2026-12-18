// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

//! A scalar aggregate can get lost when the worker inspects the individual rows
//! after computing it. Flag a discrepancy once without deciding which is right.
use super::{JsonValue, Session, json};

const REVIEW: &str = "The single number in the saved JSON differs from a one-cell SQL aggregate on the input. A later list of individual rows is not a new total. Reread the file, check the filters and signs, and repeat the aggregate on the source. If the task requires a transformation, check that separately. Correct only if needed and run code_verify with complete:true again.";

fn single_number(text: &str) -> Option<(&'static str, i64)> {
    if text.len() > 4096 || !text.trim_start().starts_with('{') {
        return None;
    }
    let JsonValue::Object(fields) = json::parse(text).ok()? else {
        return None;
    };
    let [(key, number)] = fields.as_slice() else {
        return None;
    };
    let key = match key.to_ascii_lowercase().as_str() {
        "sum" | "total" => "sum",
        "min" | "minimum" => "min",
        "max" | "maximum" => "max",
        "count" => "count",
        _ => return None,
    };
    Some((key, number.as_i64()?))
}

// Inspect only the projection of a successful query. Hide parenthesized
// subqueries, arguments, strings and quoted identifiers. A formula involving
// an aggregate, a grouped or compound query is too ambiguous for this check.
fn direct_aggregate(sql: &str, function: &str) -> bool {
    if sql.len() > 8192 || sql.contains("--") || sql.contains("/*") {
        return false;
    }
    let mut outer = String::new();
    let mut depth = 0usize;
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' | '[' | '\x60' => {
                let end = if c == '[' { ']' } else { c };
                loop {
                    if !chars.by_ref().any(|a| a == end) {
                        return false;
                    }
                    if end == ']' || chars.next_if_eq(&end).is_none() {
                        break;
                    }
                }
                if depth == 0 {
                    outer.push_str(" ? ");
                }
            }
            '(' => {
                if depth == 0 {
                    outer.push_str(" () ");
                }
                depth += 1;
            }
            ')' if depth == 0 => return false,
            ')' => depth -= 1,
            _ if depth == 0 => outer.push(c.to_ascii_lowercase()),
            _ => {}
        }
    }
    if depth != 0 {
        return false;
    }
    let mut words = outer.split_ascii_whitespace();
    if !words.any(|w| w == "select") || words.next() != Some(function) || words.next() != Some("()")
    {
        return false;
    }
    match words.next() {
        Some("from") => {}
        Some("as") if words.next().is_some() && words.next() == Some("from") => {}
        _ => return false,
    }
    !words.any(|word| matches!(word, "group" | "union" | "intersect" | "except" | "select"))
}

fn disagrees<'a>(
    answer: &str,
    computations: impl Iterator<Item = (&'a JsonValue, &'a JsonValue)>,
    inputs: &[String],
    target: &str,
) -> bool {
    let Some((function, submitted)) = single_number(answer) else {
        return false;
    };
    let mut source = None;
    // Newest first. Only a detail table from the same immutable input may
    // intervene. A subsequent scalar or a changed source supersedes the total.
    for (args, result) in computations {
        let Some(path) = args.get("path").and_then(JsonValue::as_str) else {
            return false;
        };
        let Some(hash) = result.get("sha256").and_then(JsonValue::as_str) else {
            return false;
        };
        if path == target
            || result.get("ok").and_then(JsonValue::as_bool) != Some(true)
            || result.get("path").and_then(JsonValue::as_str) != Some(path)
            || !inputs.iter().any(|s| s == path)
            || source.is_some_and(|s| s != (path, hash))
        {
            return false;
        }
        source = Some((path, hash));
        let Some(rows) = result.get("value").and_then(JsonValue::as_array) else {
            return false;
        };
        let [JsonValue::Array(row)] = rows.as_slice() else {
            if rows.len() > 1 && rows.iter().all(|r| r.as_array().is_some()) {
                continue;
            }
            return false;
        };
        let [cell] = row.as_slice() else {
            if row.len() > 1 {
                continue;
            }
            return false;
        };
        return cell.as_i64().is_some_and(|n| n != submitted)
            && args
                .get("expr")
                .and_then(JsonValue::as_str)
                .is_some_and(|sql| direct_aggregate(sql, function));
    }
    false
}

impl Session<'_> {
    pub(super) fn aggregate_reminder(&self, draft: &crate::sealed::Draft) -> Option<&'static str> {
        let [target] = draft.write_scope.as_slice() else {
            return None;
        };
        let answer = self.last_full_write(target)?;
        let calls = self
            .turns
            .iter()
            .rev()
            .flat_map(|t| t.tool_calls.iter().zip(&t.tool_results).rev())
            .filter(|(call, _)| call.name == "code_compute")
            .map(|(call, result)| (&call.arguments, result));
        disagrees(answer, calls, &draft.inputs, target).then_some(REVIEW)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SQL: &str = "WITH lines AS (SELECT cost, kind FROM data) SELECT SUM(CASE WHEN kind = 'refund' THEN -cost ELSE cost END) AS net FROM lines";
    fn request(sql: &str) -> JsonValue {
        JsonValue::Object(vec![
            ("expr".into(), JsonValue::String(sql.into())),
            ("path".into(), JsonValue::String("lines.csv".into())),
        ])
    }
    fn receipt(value: &str, hash: &str) -> JsonValue {
        JsonValue::Object(vec![
            ("ok".into(), JsonValue::Bool(true)),
            ("path".into(), JsonValue::String("lines.csv".into())),
            ("sha256".into(), JsonValue::String(hash.into())),
            ("value".into(), json::parse(value).unwrap()),
        ])
    }

    #[test]
    fn only_a_single_integer_with_a_known_aggregate_name() {
        for (text, kind, n) in [
            (r#"{"total":-3}"#, "sum", -3),
            (r#"{"SUM":0}"#, "sum", 0),
            (r#"{"minimum":11}"#, "min", 11),
            (r#"{"count":74}"#, "count", 74),
            (r#"{"Max":90}"#, "max", 90),
        ] {
            assert_eq!(single_number(text), Some((kind, n)));
        }
        for text in [
            "{}",
            "[34]",
            "7",
            r#"{"id":11}"#,
            r#"{"sum":"4"}"#,
            r#"{"total":3.2}"#,
            r#"{"min":1,"max":2}"#,
            r#"{"sum":1,"sum":2}"#,
        ] {
            assert_eq!(single_number(text), None, "{text}");
        }
    }

    #[test]
    fn a_subquery_or_literal_does_not_establish_a_final_aggregate() {
        assert!(direct_aggregate(SQL, "sum"));
        assert!(direct_aggregate("select count (*) from data", "count"));
        assert!(direct_aggregate("SELECT MIN(\"a)b\") FROM data", "min"));
        assert!(direct_aggregate(
            "SELECT max(x) FROM data WHERE name='can''t (stop)'",
            "max"
        ));
        for sql in [
            "select sum(x)*5 from data",
            "select sum(x) over () from data",
            "select count(x) from data",
            "with t as (select sum(x) from data) select value from t",
            "select 'select sum(x) from data' from data",
            "select sum(x) from data group by team",
            "select sum(x) from data union select 7",
            "select sum(x) from data /* ambiguous */",
            "select sum(x, y) + 1 from data",
            "select sum(x from data",
        ] {
            assert!(!direct_aggregate(sql, "sum"), "{sql}");
        }
    }

    #[test]
    fn retain_the_total_across_detail_rows_but_respect_a_new_result() {
        let args = request(SQL);
        let details = request("SELECT cost, kind FROM data");
        let sum = receipt("[[-7]]", "a");
        let rows = receipt(r#"[[13,"sale"],[20,"refund"]]"#, "a");
        let grant = ["lines.csv".to_owned()];
        let order = [(&details, &rows), (&args, &sum)];
        assert!(disagrees(
            r#"{"total":13}"#,
            order.into_iter(),
            &grant,
            "net.txt"
        ));
        assert!(!disagrees(
            r#"{"total":-7}"#,
            order.into_iter(),
            &grant,
            "net.txt"
        ));
        assert!(!disagrees(
            r#"{"count":1}"#,
            order.into_iter(),
            &grant,
            "net.txt"
        ));
        for latest in [
            receipt("[[13]]", "a"),
            receipt("[[0,2],[4,6]]", "b"),
            receipt("[[null]]", "a"),
            receipt("5", "a"),
        ] {
            assert!(!disagrees(
                r#"{"total":13}"#,
                [(&args, &latest), (&args, &sum)].into_iter(),
                &grant,
                "net.txt"
            ));
        }
    }

    #[test]
    fn skip_ambiguous_or_ungranted_source_and_the_output_itself() {
        let args = request(SQL);
        let sum = receipt("[[22]]", "b");
        let offer = r#"{"sum":21}"#;
        let grant = ["lines.csv".to_owned()];
        assert!(!disagrees(
            offer,
            [(&args, &sum)].into_iter(),
            &[],
            "net.json"
        ));
        assert!(!disagrees(
            offer,
            [(&args, &sum)].into_iter(),
            &grant,
            "lines.csv"
        ));
        let missing = json::parse(r#"{"ok":false}"#).unwrap();
        assert!(!disagrees(
            offer,
            [(&args, &missing), (&args, &sum)].into_iter(),
            &grant,
            "net.json"
        ));
    }
}
