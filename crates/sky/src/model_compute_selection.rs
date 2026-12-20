// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

//! Exact, bounded decisions over a single selected table. No expressions,
//! paths or commands are evaluated from the input cells.
use super::{Budget, J, MAX_RESULT_BYTES, R, Value, input, json, sql};
use std::collections::{BTreeMap, BTreeSet};

const MAX_ROWS: usize = 96;
pub(super) const FORM: &str = concat!(
    "Supply path and an expr with JSON arguments: ",
    "knapsack([\"id\",\"group\",\"cost\",\"value\"],capacity,gap) or ",
    "earliest_path([\"id\",\"from\",\"to\",\"depart\",\"arrive\"],\"start\",\"end\",ready,wait,[\"excluded_id\"]). ",
    "Replace column names with the actual headers. Use [] for no exclusions."
);
pub(super) const TABLE: &str = "Use 1 to 96 rows with unique short IDs, existing columns, nonempty keys and integer measures. Costs must be positive, arrival after departure, and excluded IDs present.";
pub(super) const SIZE: &str =
    "Selection exceeded the result limit of 2048 bytes. Use a smaller projection with SQL.";

pub(super) fn requested(expr: &str) -> bool {
    let expr = expr.trim_start();
    expr.starts_with("knapsack(") || expr.starts_with("earliest_path(")
}

type Rows<const N: usize> = Vec<[String; N]>;

enum Query {
    Knapsack {
        fields: [String; 4],
        capacity: i64,
        gap: i64,
    },
    Path {
        fields: [String; 5],
        start: String,
        end: String,
        ready: i64,
        wait: i64,
        exclude: BTreeSet<String>,
    },
}

fn name(v: &J) -> R<String> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.len() <= 1024)
        .map(String::from)
        .ok_or(FORM)
}

fn fields<const N: usize>(v: &J) -> R<[String; N]> {
    v.as_array()
        .filter(|a| a.len() == N)
        .ok_or(FORM)?
        .iter()
        .map(name)
        .collect::<R<Vec<_>>>()?
        .try_into()
        .map_err(|_| FORM)
}

fn nonnegative(v: &J) -> R<i64> {
    v.as_i64().filter(|n| *n >= 0).ok_or(FORM)
}

fn parse(expr: &str) -> R<Query> {
    let (function, arg) = expr.trim().split_once('(').ok_or(FORM)?;
    let body = arg.strip_suffix(')').ok_or(FORM)?;
    let args = json::parse(&format!("[{body}]")).map_err(|_| FORM)?;
    match (function, args.as_array().ok_or(FORM)?.as_slice()) {
        ("knapsack", [cols, cap, gap]) => Ok(Query::Knapsack {
            fields: fields(cols)?,
            capacity: nonnegative(cap)?,
            gap: nonnegative(gap)?,
        }),
        ("earliest_path", [cols, start, end, ready, wait, skip]) if start != end => {
            let ids = skip
                .as_array()
                .filter(|x| x.len() <= MAX_ROWS)
                .ok_or(FORM)?;
            let exclude = ids.iter().map(name).collect::<R<BTreeSet<_>>>()?;
            if !exclude.iter().all(|s| sql::label(s)) {
                return Err(FORM);
            }
            Ok(Query::Path {
                fields: fields(cols)?,
                start: name(start)?,
                end: name(end)?,
                ready: ready.as_i64().ok_or(FORM)?,
                wait: nonnegative(wait)?,
                exclude,
            })
        }
        _ => Err(FORM),
    }
}

fn active_state(value: &str) -> Option<bool> {
    match value.to_lowercase().as_str() {
        "active" | "restored" | "reinstated" | "on" | "enabled" | "активен" | "восстановлен" => {
            Some(true)
        }
        "cancelled" | "canceled" | "inactive" | "off" | "disabled" | "отменен" | "отменён" => {
            Some(false)
        }
        _ => None,
    }
}

// A complete read of an ordered two-field status log can justify asking the
// worker to recheck its inputs. It cannot change a query or the solver result.
fn final_states(text: &str) -> Option<BTreeMap<String, bool>> {
    if text.len() > 32768 {
        return None;
    }
    let mut lines = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let (number, row) = line.split_once(':')?;
        if index >= 2 * MAX_ROWS || number.parse::<usize>().ok()? != index + 1 {
            return None;
        }
        lines.push(row.strip_prefix(' ').unwrap_or(row));
    }
    let mut states = BTreeMap::new();
    let first = *lines.first()?;
    // Keep headerless whitespace logs, including tabs. For a table require
    // an explicit ID/status header and reject the entire read on a bad row.
    let sep = first.chars().find(|c| matches!(c, ',' | '\t'));
    let plain = first
        .split_whitespace()
        .nth(1)
        .and_then(active_state)
        .is_some();
    if let Some(sep) = sep.filter(|_| !plain) {
        let table = input::table(&lines.join("\n"), sep, &mut Budget::new()).ok()?;
        let [key, status] = table.headers.as_slice() else {
            return None;
        };
        if !matches!(
            key.to_ascii_lowercase().as_str(),
            "id" | "code" | "event_id" | "trip_id" | "route_id"
        ) || !matches!(status.to_ascii_lowercase().as_str(), "state" | "status")
        {
            return None;
        }
        for item in table.rows {
            let Value::Row(row, _) = item else {
                return None;
            };
            let Value::Text(id) = row.get(key)? else {
                return None;
            };
            let Value::Text(value) = row.get(status)? else {
                return None;
            };
            if !sql::label(id) {
                return None;
            }
            states.insert(id.to_string(), active_state(value)?);
        }
    } else {
        for line in lines {
            let mut fields = line.split_whitespace();
            let id = fields.next()?;
            let active = active_state(fields.next()?)?;
            if !sql::label(id) || fields.next().is_some() {
                return None;
            }
            states.insert(id.to_string(), active);
        }
    }
    Some(states)
}

pub(crate) fn route_update_conflict<'a>(
    expr: &str,
    result: &J,
    mut logs: impl Iterator<Item = &'a str>,
) -> bool {
    if !expr.trim_start().starts_with("earliest_path(") {
        return false;
    }
    let Ok(Query::Path { exclude, .. }) = parse(expr) else {
        return false;
    };
    let used = result.get("ids").and_then(J::as_array);
    logs.any(|text| {
        final_states(text).is_some_and(|states| {
            states.into_iter().any(|(id, active)| {
                if active {
                    exclude.contains(&id)
                } else {
                    used.is_some_and(|ids| ids.iter().any(|v| v.as_str() == Some(id.as_str())))
                }
            })
        })
    })
}

fn project<const N: usize>(data: &Value, cols: &[String; N]) -> R<Rows<N>> {
    let rows = data.list().map_err(|_| TABLE)?;
    if !(1..=MAX_ROWS).contains(&rows.len()) {
        return Err(TABLE);
    }
    let mut ids = BTreeSet::new();
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let Value::Row(row, _) = r else {
            return Err(TABLE);
        };
        let mut cells = Vec::with_capacity(N);
        for col in cols {
            let v = match row.get(col.as_str()) {
                Some(Value::Text(s)) if !s.is_empty() => s.to_string(),
                Some(Value::Int(n)) => n.to_string(),
                _ => return Err(TABLE),
            };
            cells.push(v);
        }
        if !sql::label(&cells[0]) || !ids.insert(cells[0].clone()) {
            return Err(TABLE);
        }
        out.push(cells.try_into().map_err(|_| TABLE)?);
    }
    Ok(out)
}

fn answer(ids: Vec<&str>, metrics: &[(&str, i128)]) -> J {
    let mut out = vec![(
        "ids".into(),
        J::Array(ids.into_iter().map(|s| J::String(s.into())).collect()),
    )];
    for &(key, n) in metrics {
        out.push((key.into(), J::Number(n.to_string())));
    }
    J::Object(out)
}

fn integer(s: &str) -> R<i128> {
    s.parse::<i64>().map(i128::from).map_err(|_| TABLE)
}

// Each group reads the previous frontier, so no group can contribute twice.
// At equal cost we keep the higher score, then the smaller sorted ID list.
// Positive costs preclude strict prefixes at equal cost. Merging the same
// disjoint future choices therefore preserves that lexicographic order.
fn knapsack(rows: &Rows<4>, cap: i128, gap: i128, budget: &mut Budget) -> R<J> {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for row in rows {
        let cost = integer(&row[2])?;
        if cost <= 0 {
            return Err(TABLE);
        }
        groups
            .entry(&row[1])
            .or_default()
            .push((row[0].as_str(), cost, integer(&row[3])?));
    }
    let mut frontier = BTreeMap::from([(0_i128, (0_i128, Vec::<&str>::new()))]);
    for options in groups.values() {
        let mut next = BTreeMap::new();
        for (&used, (score, ids)) in &frontier {
            for &(id, cost, gain) in options {
                budget.charge(1)?;
                let total = used + cost + if ids.is_empty() { 0 } else { gap };
                if total > cap {
                    continue;
                }
                let value = score + gain;
                let key = |(v, _): &(i128, Vec<&str>)| *v;
                if frontier.get(&total).is_some_and(|x| key(x) > value)
                    || next.get(&total).is_some_and(|x| key(x) > value)
                {
                    continue;
                }
                budget.cells(ids.len() + 1)?;
                let mut selected = ids.clone();
                selected.insert(selected.partition_point(|&other| other < id), id);
                let better =
                    |(v, list): &(i128, Vec<&str>)| value > *v || (value == *v && selected < *list);
                if frontier.get(&total).is_none_or(better) && next.get(&total).is_none_or(better) {
                    next.insert(total, (value, selected));
                }
            }
        }
        frontier.extend(next);
    }
    let Some((used, (score, ids))) = frontier
        .into_iter()
        .filter(|(used, _)| *used > 0)
        .max_by_key(|(used, (score, _))| (*score, -*used))
    else {
        return Ok(J::Null);
    };
    Ok(answer(
        ids,
        &[("value", score), ("used", used), ("remaining", cap - used)],
    ))
}

struct Event<'a> {
    id: &'a str,
    from: &'a str,
    to: &'a str,
    depart: i128,
    arrive: i128,
}

// An earlier arrival at an intermediate stop can require more hops. Keep
// one best prefix per reachable event, not just one per stop. All possible
// predecessors depart strictly earlier, even when the transfer wait is zero.
fn earliest_path(
    rows: &Rows<5>,
    start: &str,
    end: &str,
    ready: i128,
    wait: i128,
    mut exclude: BTreeSet<String>,
    budget: &mut Budget,
) -> R<J> {
    let mut events = Vec::new();
    for row in rows {
        let depart = integer(&row[3])?;
        let arrive = integer(&row[4])?;
        if depart >= arrive {
            return Err(TABLE);
        }
        if !exclude.remove(&row[0]) {
            events.push(Event {
                id: &row[0],
                from: &row[1],
                to: &row[2],
                depart,
                arrive,
            });
        }
    }
    if !exclude.is_empty() {
        return Err(TABLE);
    }
    events.sort_unstable_by_key(|e| (e.depart, e.id));
    let mut paths: Vec<(&Event<'_>, Vec<&str>)> = Vec::new();
    for e in &events {
        if e.depart < ready {
            continue;
        }
        budget.charge(paths.len() + 1)?;
        let mut ids = if e.from == start {
            Vec::new()
        } else {
            let Some((_, prefix)) = paths
                .iter()
                .filter(|(p, _)| p.to == e.from && p.arrive + wait <= e.depart)
                .min_by_key(|(_, ids)| (ids.len(), ids.as_slice()))
            else {
                continue;
            };
            prefix.clone()
        };
        ids.push(e.id);
        budget.cells(ids.len())?;
        paths.push((e, ids));
    }
    let Some((last, ids)) = paths
        .iter()
        .filter(|(e, _)| e.to == end)
        .min_by_key(|(e, ids)| (e.arrive, ids.len(), ids.as_slice()))
    else {
        return Ok(J::Null);
    };
    Ok(answer(ids.clone(), &[("arrival", last.arrive)]))
}

pub(super) fn evaluate(expr: &str, path: &str, bytes: &[u8], budget: &mut Budget) -> R<J> {
    let query = parse(expr)?;
    let table = input::load(path, bytes, budget)?;
    let value = match query {
        Query::Knapsack {
            fields,
            capacity,
            gap,
        } => knapsack(
            &project(&table, &fields)?,
            capacity.into(),
            gap.into(),
            budget,
        )?,
        Query::Path {
            fields,
            start,
            end,
            ready,
            wait,
            exclude,
        } => earliest_path(
            &project(&table, &fields)?,
            &start,
            &end,
            ready.into(),
            wait.into(),
            exclude,
            budget,
        )?,
    };
    if json::stringify(&value).len() > MAX_RESULT_BYTES {
        return Err(SIZE);
    }
    Ok(value)
}

pub(super) fn valid_answer(expr: &str, v: &J) -> bool {
    let Ok(query) = parse(expr) else { return false };
    if v == &J::Null {
        return true;
    }
    let Some(fields) = v.as_object() else {
        return false;
    };
    let Some(raw) = v
        .get("ids")
        .and_then(J::as_array)
        .filter(|a| (1..=MAX_ROWS).contains(&a.len()))
    else {
        return false;
    };
    let Some(ids): Option<Vec<_>> = raw
        .iter()
        .map(|x| x.as_str().filter(|s| sql::label(s)))
        .collect()
    else {
        return false;
    };
    let number = |key| {
        v.get(key)
            .and_then(J::as_integer_lexeme)
            .and_then(|s| s.parse::<i128>().ok().filter(|n| n.to_string() == s))
    };
    match query {
        Query::Knapsack { capacity, gap, .. } => {
            let (Some(used), Some(left), Some(score)) =
                (number("used"), number("remaining"), number("value"))
            else {
                return false;
            };
            let count = ids.len() as i128;
            fields.len() == 4
                && ids.windows(2).all(|p| p[0] < p[1])
                && (i128::from(i64::MIN) * count..=i128::from(i64::MAX) * count).contains(&score)
                && used >= count + i128::from(gap) * (count - 1)
                && used <= i128::from(capacity)
                && left == i128::from(capacity) - used
        }
        Query::Path {
            ready,
            wait,
            exclude,
            ..
        } => {
            let mut seen = BTreeSet::new();
            let lower =
                i128::from(ready) + ids.len() as i128 + i128::from(wait) * (ids.len() as i128 - 1);
            fields.len() == 2
                && number("arrival").is_some_and(|a| a >= lower && a <= i128::from(i64::MAX))
                && ids
                    .into_iter()
                    .all(|id| seen.insert(id) && !exclude.contains(id))
        }
    }
}

#[cfg(test)]
#[path = "model_compute_selection_tests.rs"]
mod tests;
