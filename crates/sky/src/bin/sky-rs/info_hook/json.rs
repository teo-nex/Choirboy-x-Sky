//! Splice one group into an already validated hooks.json. Keep other hooks,
//! order, escaping and whitespace byte-for-byte, including on uninstall.
use super::{EVENT, util};
use sky::json::JsonValue;
use std::ops::Range;

type Span = Range<usize>;

/// Immediate children, in the same order as the parsed array or object.
fn children(text: &str, container: Span) -> Vec<Span> {
    let mut result = Vec::new();
    let mut start = container.start + 1;
    let (mut depth, mut quoted, mut escaped) = (0, false, false);
    for (i, &byte) in text
        .as_bytes()
        .iter()
        .enumerate()
        .take(container.end)
        .skip(start)
    {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'[' | b'{' => depth += 1,
            b',' | b']' | b'}' if depth == 0 => {
                let part = &text[start..i];
                if !part.trim().is_empty() {
                    result.push(i - part.trim_start().len()..start + part.trim_end().len());
                }
                start = i + 1;
            }
            b']' | b'}' => depth -= 1,
            _ => {}
        }
    }
    result
}

fn field(text: &str, container: Span, key: &str) -> Option<(Span, Span)> {
    children(text, container).into_iter().find_map(|part| {
        // Only look up the two known keys. Neither contains a colon.
        let (name, value) = text[part.clone()].split_once(':')?;
        if util::parse_json(name).ok()?.as_str()? != key {
            return None;
        }
        let value = part.end - value.trim_start().len()..part.end;
        Some((part, value))
    })
}

fn append(text: &str, container: Span, item: &str) -> String {
    let mut output = text.to_owned();
    if let Some(last) = children(text, container.clone()).last() {
        output.insert_str(last.end, &format!(",{item}"));
    } else {
        output.insert_str(container.start + 1, item);
    }
    output
}

fn remove(text: &str, container: Span, item: Span) -> Option<String> {
    let parts = children(text, container);
    let i = parts.iter().position(|span| *span == item)?;
    let cut = if i > 0 {
        parts[i - 1].end..item.end
    } else if parts.len() > 1 {
        item.start..parts[1].start
    } else {
        item
    };
    let mut output = text.to_owned();
    output.replace_range(cut, "");
    Some(output)
}

fn root(text: &str) -> Span {
    text.len() - text.trim_start().len()..text.trim_end().len()
}

fn validate(text: &str) -> Result<JsonValue, String> {
    let doc = util::parse_json(text).map_err(|_| "Invalid hooks.json")?;
    doc.as_object().ok_or("Expected hooks.json object")?;
    if let Some(events) = doc.get("hooks") {
        events.as_object().ok_or("Expected hooks object")?;
        if let Some(event) = events.get(EVENT) {
            event.as_array().ok_or("Expected UserPromptSubmit array")?;
        }
    }
    Ok(doc)
}

pub(super) fn group(command: &str) -> String {
    let handler = util::obj(vec![
        ("type", util::s("command")),
        ("command", util::s(command)),
        ("timeout", util::n(3)),
    ]);
    util::obj(vec![("hooks", JsonValue::Array(vec![handler]))]).to_string()
}

pub(super) fn install(text: Option<&str>, group: &str) -> Result<(&'static str, String), String> {
    let event = format!(r#""{EVENT}":[{group}]"#);
    let hooks = format!(r#""hooks":{{{event}}}"#);
    let Some(text) = text else {
        return Ok(("file", format!("{{{hooks}}}\n")));
    };
    let doc = validate(text)?;
    if doc
        .get("hooks")
        .is_some_and(|h| h.to_string().contains("sky-info-hook"))
    {
        return Ok(("preserved", text.to_owned()));
    }
    let (origin, updated) = match field(text, root(text), "hooks") {
        None => ("root", append(text, root(text), &hooks)),
        Some((_, events)) => match field(text, events.clone(), EVENT) {
            None => ("event", append(text, events, &event)),
            Some((_, groups)) => ("group", append(text, groups, group)),
        },
    };
    validate(&updated)?;
    Ok((origin, updated))
}

pub(super) fn owned(text: &str, group: &str, origin: &str) -> Option<String> {
    let doc = validate(text).ok()?;
    let events = doc.get("hooks")?.as_object()?;
    let groups = doc.get("hooks")?.get(EVENT)?.as_array()?;
    let mut matches = groups
        .iter()
        .enumerate()
        .filter(|(_, g)| g.to_string() == group);
    let (index, _) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let (hooks_field, hooks) = field(text, root(text), "hooks")?;
    let (event_field, array) = field(text, hooks.clone(), EVENT)?;
    if groups.len() == 1 && origin != "group" {
        if events.len() == 1 && matches!(origin, "root" | "file") {
            if origin == "file" && doc.as_object()?.len() == 1 {
                return Some(String::new());
            }
            return remove(text, root(text), hooks_field);
        }
        return remove(text, hooks, event_field);
    }
    let item = children(text, array.clone()).get(index)?.clone();
    remove(text, array, item)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lossless_roundtrip() {
        let own = group(r#"'/a "x"/sky' sky-info-hook"#);
        for input in [
            "{}",
            " \r\n{ \"hooks\" : {  } }\r\n",
            r#"{"notes":"[}]","hooks":{"SessionStart":[]}}"#,
            r#"{ "hooks" : { "UserPromptSubmit" : [  ] } }"#,
            r#"{"h\u006foks":{"UserPromptSubmit":[{"hooks":[{"command":"a\\\"b[]},( Ω"}]}]}}"#,
        ] {
            let (origin, updated) = install(Some(input), &own).unwrap();
            assert_eq!(owned(&updated, &own, origin).as_deref(), Some(input));
        }
    }
}
