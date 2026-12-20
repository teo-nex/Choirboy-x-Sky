# What did Sky save?

[Русский](RESULTS.ru.md) · [Price your own runs](BENCHMARKS.md) · [Paired usage data](../research/sky-5.0.8-rc4.json)

**Teo, the author of Sky, confirmed 74.44% lower estimated API cost without a drop in accepted solutions on the main prepared test.** Both sides passed 48/48. This measures **5.0.8 RC4** at `d15e4963dc9290aae96dddc9e14e4a73e1af7def` on 19–20 December 2026 UTC. The skill and updated agent instructions came later.

![Prepared control, estimated API cost. Solo $1.83584, Sky $0.46918, 48/48 each.](../site/assets/sky-control.svg)

## Same parent, different division of work

Both sides used clean Codex with Astra 6.3 High. The second side delegated to Sky with Luna 6 High. Both went through the same local OmniRoute gateway. Costs use the reported cache hits and the fixed rates below. Time is summed elapsed seconds per arm, including the wait for Sky.

| Workflow | Solo passes | Sky passes | Solo USD | Sky parent + worker USD | Saved | Seconds, solo → Sky |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Main, prepared | 48/48 | 48/48 | $1.83583720 | $0.46917732 | **74.44%** | 1,055.364 → 1,250.764 |
| Short, prepared | 11/11 | 11/11 | $0.47188240 | $0.10801538 | **77.11%** | 231.130 → 318.425 |
| Click fixes, ordinary tools | 10/10 | 10/10 | $0.46827400 | $0.45328156 | **3.20%** | 122.116 → 295.629 |

**Main.** Twenty-four synthetic regression tasks were already familiar from development. Each ran twice with the order of the arms reversed. All 96 results passed independent checks. Savings reached 50% or more in every pair. Total tokens fell 6.47%, from 1,043,000 to 975,555. Summed elapsed time rose 18.51%.

**Short.** Six SkyBench Public tasks passed on both sides at $0.25712360 vs $0.05387897 (79.05% saved). Five TeoBench tasks passed at $0.21475880 vs $0.05413641 (74.79% saved). These are subsets of the short row, not full leaderboard scores.

Both prepared suites used isolated Codex CLI 0.172.0. The assignment and grading rules matched within each pair. The solo agent used `project.run`. The Sky harness prepared a compact request and checked delivery. Tool instructions differed. External task preparation is outside the price estimate.

**Click 8.2.1.** With ordinary tools in Codex CLI 0.178.0, the parent prepared the request itself. Five injected regressions ran in both orders. The file was unknown within a package of 16 modules. Both arms passed the original scope checks, public and hidden examples and project tests. A follow-up check on the two Unicode choice runs found an extra autocomplete suggestion for `STRASS` in one Sky result. Including that criterion gives **10/10 solo and 9/10 Sky**, making Sky 7.55% more expensive per accepted fix. Sky was cheaper in seven pairs and took 142.09% longer in total. Small changes leave less work to shift off the parent.

## Why Luna 6 changes the price

| Main test | Responses | Total input | Cached input | Hit rate | Output | Estimated USD |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Solo · Astra 6.3 | 172 | 1,022,082 | 944,413 | 92.40% | 20,918 | $1.83583720 |
| Sky · Astra 6.3 | 96 | 490,152 | 473,596 | 96.62% | 3,293 | $0.45360640 |
| Sky · Luna 6 | 142 | 462,660 | 449,112 | 97.07% | 19,450 | $0.01557092 |

Luna handled file work at 1/80 of Astra's uncached input and output rates. It accounted for **3.32%** of the Sky side's cost. The parent still made the decisions. Repeating the worker's entire investigation on Astra can erase that advantage. Inspect the relevant diff, check results and any unresolved risks.

| Model | Uncached input | Cached input | Output |
| --- | ---: | ---: | ---: |
| `gpt-6.3-astra` | $8.00 | $0.40 | $40.00 |
| `gpt-6-luna` | $0.10 | $0.01 | $0.50 |

Rates are USD per million tokens for this study. Output includes reasoning. Cached reads are a subset of input. The [calculator](BENCHMARKS.md) sums every measured parent and worker attempt. Savings equal `100 × (1 − total Sky USD / total solo USD)`. Subscription debits, quota and invoices were outside the measurement.

**Cache sensitivity.** Giving both parents the smaller first-request cache hit count within each pair leaves **72.68%** savings on the main test. Pricing all inputs at uncached rates leaves **54.41%**. These are repricings of recorded usage. They do not predict how a fresh session will behave.

## What was counted

The table covers **69 pairs, 40 distinct tasks, 138 attempts and 615/615 metered responses**. Each suite is priced separately. For the main row the complete sixth round ran cleanly. The first five rounds had interruptions, capture problems or gateway incidents including HTTP 429 and 502. They were kept separate as whole rounds. No individual failed task was swapped out of the selected round.

Across the broader development cycle, 897 attempts included earlier candidates, comparison builds and interrupted work. The 4,052 metered responses amounted to $24.03447618. Seven earlier client requests lacked usage and a gateway retry also lacked usage. Their costs remain unknown. Development spend is separate from the paired comparison.

The [public dataset](../research/sky-5.0.8-rc4.json) contains disjoint usage aggregates by pair, arm, role and model. It excludes prompts, private files and responses. The figures can be recomputed offline. The aggregates alone cannot independently grade the original answers.

```sh
python3 -B scripts/sky_costs.py research/sky-5.0.8-rc4.json
python3 -B scripts/test_sky_costs.py
```

[5.0.2 over SSH](RESEARCH.md) used different tasks and controls. [Earlier studies](RESEARCH-ARCHIVE.md) · [Back to Sky](../README.md)
