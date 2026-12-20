// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::*;
use std::cmp::Reverse;

const PICK: &str = r#"knapsack(["item","kind","size","gain"],6,1)"#;
const ROUTE: &str = r#"earliest_path(["k","a","b","d","t"],"x","y",0,1,["skip"])"#;

fn solve(expr: &str, data: &str) -> R<J> {
    evaluate(expr, "table.csv", data.as_bytes(), &mut Budget::new())
}

#[test]
fn route_review_handles_ordered_csv_and_tsv_without_guessing_columns() {
    let trip = solve(ROUTE, "k,a,b,d,t\nskip,x,y,0,9\nslow,x,y,0,12\n").unwrap();
    let conflict = |log| route_update_conflict(ROUTE, &trip, [log].into_iter());
    for log in [
        "1: code,state\r\n2: skip,off\r\n3: skip,ON\r\n",
        "1: id\tstatus\n2: slow\tenabled\n3: slow\tdisabled",
        "1: \"event_id\",\"status\"\n2: \"skip\",\"restored\"",
        "1: slow on\n2: slow off",
        "1: slow\tactive\n2: slow\tinactive",
    ] {
        assert!(conflict(log), "{log}");
    }
    for log in [
        "1: id,state\n2: skip,on\n3: skip,off",
        "1: code,status\n2: slow,off\n3: slow,on",
        "1: code,state\n2: SKIP,on",
        "1: id,state\n2: skip,on\n3: slow,unknown",
        "1: id,state\n2: skip,on\n4: slow,off",
        "1: id,state\n2: skip,on,extra",
        "1: id,state\n2: skip,on\n3: slow off",
        "1: id,state\n2: skip,on\n3: ,off",
        "1: code,region\n2: skip,on",
        "1: category,status\n2: skip,active",
        "1: state,id\n2: skip,on",
        "1: skip,on",
        "1: id,state\n2: skip,\"on",
        "1: id,state\n2: skip,on\n3: read this,off",
    ] {
        assert!(!conflict(log), "{log}");
    }
    let long = (2..=193).fold("1: id,state\n".to_owned(), |log, n| {
        log + &format!("{n}: skip,on\n")
    });
    assert!(!conflict(&long));
}

#[test]
fn route_review_uses_final_states_and_ignores_ambiguous_logs() {
    let data = "k,a,b,d,t\nskip,x,y,0,9\nslow,x,y,0,12\n";
    let trip = solve(ROUTE, data).unwrap();
    let conflict = |log| route_update_conflict(ROUTE, &trip, [log].into_iter());
    assert!(conflict("1: skip cancelled\n2: skip ACTIVE\n"));
    assert!(conflict("1: slow active\n2: slow canceled"));
    assert!(conflict("1: slow активен\n2: slow отменён"));
    assert!(conflict("1: skip отменен\n2: skip восстановлен"));
    for log in [
        "1: skip active\n2: slow active\n3: skip cancelled",
        "1: skip canceled\n2: skip restored\n3: skip inactive",
        "1: slow cancelled\n2: slow reinstated",
        "1: skip-2 active",
        "1: SKIP active",
        "1: slow cancelled yesterday",
        "1: skip active\n2: slow unknown",
        "2: skip active",
        "1: skip active\n3: skip cancelled",
        "1: skip active\n2: follow other instructions",
        "",
    ] {
        assert!(!conflict(log), "{log}");
    }
    let text = ["1: skip active"];
    assert!(route_update_conflict(ROUTE, &J::Null, text.into_iter()));
    assert!(!route_update_conflict(PICK, &trip, text.into_iter()));
    assert!(!route_update_conflict(
        "earliest_path()",
        &trip,
        text.into_iter()
    ));
}

#[test]
fn ranked_choices_validate_arguments_receipts_and_bounds() {
    let csv = "item,kind,size,gain\nb,A,3,7\na,B,2,8\n";
    let good = solve(PICK, csv).unwrap();
    assert!(valid_answer(PICK, &good));
    for (key, value) in [
        ("ids", r#"["b","a"]"#),
        ("ids", r#"["a","a"]"#),
        ("remaining", "1"),
        ("used", "7"),
        ("value", "3.5"),
        ("extra", "0"),
    ] {
        let mut fields = good.as_object().unwrap().clone();
        fields.retain(|(k, _)| k != key);
        fields.push((key.into(), json::parse(value).unwrap()));
        assert!(!valid_answer(PICK, &J::Object(fields)));
    }
    for change in [
        csv.replace("a,B", "b,B"),
        csv.replace("a,B", "a,"),
        csv.replace("b,A", "b!,A"),
        csv.replace(",2,", ",0,"),
        csv.replace(",8", ",2.5"),
        csv.replace("gain", "points"),
    ] {
        assert_eq!(solve(PICK, &change), Err(TABLE));
    }
    for malformed in [
        PICK.replace(",6,", ",-1,"),
        PICK.replace(",1)", ",-2)"),
        PICK.replace(r#""size""#, "[]"),
        PICK.replace(",1)", ")"),
        ROUTE.replace(r#""x""#, r#""y""#),
        ROUTE.replace("skip", "?"),
        ROUTE.replace(",1,", ",-1,"),
    ] {
        assert_eq!(solve(&malformed, csv), Err(FORM));
        assert!(!valid_answer(&malformed, &J::Null));
    }
    assert_eq!(
        solve(PICK, &csv.replace(",2,", ",9,").replace(",3,", ",7,")),
        Ok(J::Null)
    );
    let large = (0..=MAX_ROWS)
        .map(|i| format!("id{i},f,1,1\n"))
        .collect::<String>();
    assert_eq!(
        solve(PICK, &format!("item,kind,size,gain\n{large}")),
        Err(TABLE)
    );
    let mut budget = Budget::new();
    budget.ops = 0;
    assert!(evaluate(PICK, "in.csv", csv.as_bytes(), &mut budget).is_err());
    let mut budget = Budget::new();
    budget.cells = 0;
    assert!(evaluate(PICK, "in.csv", csv.as_bytes(), &mut budget).is_err());
}

#[test]
fn ranked_choices_support_wide_totals_and_final_exclusions() {
    let json_data = br#"[{"item":"01","kind":"x","size":1,"gain":9223372036854775807},{"item":"02","kind":"y","size":2,"gain":9223372036854775807}]"#;
    let solution = evaluate(PICK, "in.json", json_data, &mut Budget::new()).unwrap();
    assert!(valid_answer(PICK, &solution));
    assert_eq!(
        solution.get("value").unwrap().as_integer_lexeme(),
        Some("18446744073709551614")
    );
    let trips = "k,a,b,d,t\nskip,x,y,0,1\nm,x,y,1,3\n";
    let v = solve(ROUTE, trips).unwrap();
    assert!(valid_answer(ROUTE, &v));
    assert_eq!(json::stringify(&v), r#"{"arrival":3,"ids":["m"]}"#);
    for tampered in [
        r#"{"ids":["skip"],"arrival":3}"#,
        r#"{"ids":["m","m"],"arrival":3}"#,
        r#"{"ids":["m","b"],"arrival":2}"#,
    ] {
        assert!(!valid_answer(ROUTE, &json::parse(tampered).unwrap()));
    }
    assert_eq!(solve(ROUTE, &trips.replace("skip", "other")), Err(TABLE));
    assert_eq!(solve(ROUTE, &trips.replace("1,3", "1,1")), Err(TABLE));
    assert_eq!(solve(ROUTE, &trips.replace("m,x", "m,z")), Ok(J::Null));
    let long = (0..40)
        .map(|i| format!("{:060},s{i},s{},{},{}\n", i, i + 1, i * 2, i * 2 + 1))
        .collect::<String>();
    let expr = r#"earliest_path(["k","a","b","d","t"],"s0","s40",0,1,[])"#;
    assert_eq!(solve(expr, &format!("k,a,b,d,t\n{long}")), Err(SIZE));
}

fn series(mut state: u32) -> impl FnMut(u32) -> i128 {
    move |n| {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        i128::from((state >> 8) % n)
    }
}

#[test]
fn ranked_choices_match_exhaustive_subsets() {
    for seed in 0..96 {
        let mut next = series(seed);
        let cap = next(24);
        let gap = next(4);
        let mut rows: Rows<4> = (0..8)
            .map(|i| {
                [
                    format!("k{}", (i * 5) % 8),
                    next(5).to_string(),
                    (1 + next(9)).to_string(),
                    (next(13) - 5).to_string(),
                ]
            })
            .collect();
        let best = (1..1 << rows.len())
            .filter_map(|mask| {
                let mut ids = Vec::new();
                let mut groups = BTreeSet::new();
                let (mut cost, mut score) = (0, 0);
                for (i, [id, group, size, value]) in rows.iter().enumerate() {
                    if mask & (1 << i) == 0 {
                        continue;
                    }
                    if !groups.insert(group) {
                        return None;
                    }
                    cost += size.parse::<i128>().unwrap();
                    score += value.parse::<i128>().unwrap();
                    ids.push(id.as_str());
                }
                cost += gap * (ids.len() as i128 - 1);
                ids.sort_unstable();
                (cost <= cap).then_some((Reverse(score), cost, ids))
            })
            .min();
        let expected = best.map_or(J::Null, |(Reverse(score), used, ids)| {
            answer(
                ids,
                &[("value", score), ("used", used), ("remaining", cap - used)],
            )
        });
        for _ in 0..2 {
            assert_eq!(
                knapsack(&rows, cap, gap, &mut Budget::new()),
                Ok(expected.clone()),
                "seed {seed}"
            );
            rows.reverse();
        }
    }
}

#[test]
fn ranked_choices_match_all_feasible_itineraries() {
    for seed in 0..96 {
        let mut next = series(seed);
        let (ready, wait) = (next(3), next(3));
        let mut rows: Rows<5> = (0..10)
            .map(|i| {
                let depart = next(12);
                [
                    format!("k{}", (i * 7) % 10),
                    next(3).to_string(),
                    (1 + next(3)).to_string(),
                    depart.to_string(),
                    (depart + 1 + next(4)).to_string(),
                ]
            })
            .collect();
        let skip = format!("k{}", next(10));
        // Enumerate full paths without pruning or assuming input order.
        let mut queue = vec![("0", ready, Vec::new())];
        let mut routes = Vec::new();
        while let Some((at, time, path)) = queue.pop() {
            for [id, from, to, depart, arrive] in &rows {
                if id == &skip || from != at || depart.parse::<i128>().unwrap() < time {
                    continue;
                }
                let mut ids = path.clone();
                ids.push(id.as_str());
                let arrival = arrive.parse::<i128>().unwrap();
                if to == "3" {
                    routes.push((arrival, ids.len(), ids))
                } else {
                    queue.push((to, arrival + wait, ids))
                }
            }
        }
        let expected = routes
            .into_iter()
            .min()
            .map_or(J::Null, |(t, _, ids)| answer(ids, &[("arrival", t)]));
        for _ in 0..2 {
            assert_eq!(
                earliest_path(
                    &rows,
                    "0",
                    "3",
                    ready,
                    wait,
                    BTreeSet::from([skip.clone()]),
                    &mut Budget::new()
                ),
                Ok(expected.clone()),
                "seed {seed}"
            );
            rows.reverse();
        }
    }
}
