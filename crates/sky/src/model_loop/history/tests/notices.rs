// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::*;

#[test]
fn bounded_reminders_are_append_only_and_leave_short_runs_untouched() {
    let mut history = json::parse(r#"[{"role":"user","content":"task"}]"#).unwrap();
    let mut stage = BudgetNotices::default();
    let mut limits = Limits {
        max_turns: 32,
        max_tool_calls: 96,
        max_context_bytes: 4096,
    };
    let original = history.clone();
    append_budget_notice(&mut history, &limits, 5, 23, &mut stage);
    assert_eq!(history, original);
    append_budget_notice(&mut history, &limits, 6, 48, &mut stage);
    let first = history.clone();
    assert_eq!(first.as_array().unwrap().len(), 2);
    append_budget_notice(&mut history, &limits, 9, 60, &mut stage);
    assert_eq!(history, first);
    append_budget_notice(&mut history, &limits, 26, 70, &mut stage);
    assert_eq!(&history.as_array().unwrap()[..2], first.as_array().unwrap());
    limits.max_context_bytes = 16;
    let mut limited = original.clone();
    append_budget_notice(&mut limited, &limits, 29, 90, &mut BudgetNotices::default());
    assert_eq!(limited, original);
}
