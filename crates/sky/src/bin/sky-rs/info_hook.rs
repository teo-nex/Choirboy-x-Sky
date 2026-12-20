//! Codex invokes this command for every submission. Unrelated or malformed
//! events must be silent. The only possible output is the bundled skill body.
use super::{info_skill, install, registration, util};
use sky::json::{JsonValue, MAX_CONTROL_JSON_BYTES};
use std::io::{self, Read, Write};

mod json;
mod profile;
pub(super) use profile::{KEY, detach, register};

const EVENT: &str = "UserPromptSubmit";

fn mentions_sky(prompt: &str) -> bool {
    let lower = prompt.to_lowercase();
    // An explicit mention already loads the skill in Codex.
    if lower.contains("$sky-info") {
        return false;
    }
    let mut words = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .peekable();
    let mut last = "";
    while let Some(word) = words.next() {
        let next = words.peek().copied().unwrap_or_default();
        match word {
            "скай" | "ская" | "скаю" | "скаем" | "скаём" | "скае" | "скайбенч" | "скайбенча"
            | "скайбенче" | "skybench" | "skyrs" => return true,
            "sky" => {
                let product = [
                    "rs",
                    "info",
                    "bench",
                    "benchmark",
                    "delegate",
                    "status",
                    "result",
                    "costs",
                    "mcp",
                    "skill",
                    "worker",
                ];
                let weather = [
                    "blue", "night", "clear", "dark", "starry", "cloudy", "evening", "morning",
                ];
                let other = [
                    "blue", "news", "sports", "tv", "lounge", "diving", "line", "above",
                ];
                if product.contains(&next)
                    || last == "nex"
                    || (!weather.contains(&last)
                        && !other.contains(&next)
                        && !(last == "the" && matches!(next, "" | "is")))
                {
                    return true;
                }
            }
            _ => {}
        }
        last = word;
    }
    false
}

fn context(input: &str) -> Option<JsonValue> {
    let event = sky::json::parse_control(input).ok()?;
    if util::get_str(&event, "hook_event_name")? != EVENT
        || !mentions_sky(util::get_str(&event, "prompt")?)
    {
        return None;
    }
    let config = registration::profile_path().ok()?;
    let body = info_skill::instructions(&config)?;
    Some(util::obj(vec![(
        "hookSpecificOutput",
        util::obj(vec![
            ("hookEventName", util::s(EVENT)),
            (
                "additionalContext",
                util::s(format!("Sky (sky-info skill)\n{body}")),
            ),
        ]),
    )]))
}

pub(super) fn run() {
    let mut input = String::new();
    if io::stdin()
        .lock()
        .take(MAX_CONTROL_JSON_BYTES as u64 + 1)
        .read_to_string(&mut input)
        .is_ok()
        && let Some(output) = context(&input)
    {
        let _ = writeln!(io::stdout().lock(), "{output}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_mentions_and_ordinary_prompts() {
        for prompt in [
            "Что такое Скай?",
            "цена Ская",
            "работать со скаем",
            "поручи Скаю ревью",
            "Sky 5.0.8",
            "run the Sky benchmark",
            "тео и скайбенч",
            "sky_costs.py",
            "Use sky_delegate",
            "Can Sky review my PR?",
            "install sky-rs",
            "teo-nex/Sky",
        ] {
            assert!(mentions_sky(prompt), "{prompt}");
        }
        for prompt in [
            "",
            "сколько стоит код?",
            "запускай тесты",
            "Skype, скайп",
            "skyline",
            "the sky is blue",
            "take a picture of the sky",
            "blue sky",
            "night sky",
            "Sky News",
            "Why is the sky blue?",
            "Review this PR",
            "$sky-info explain Sky",
        ] {
            assert!(!mentions_sky(prompt), "{prompt}");
        }
    }
}
