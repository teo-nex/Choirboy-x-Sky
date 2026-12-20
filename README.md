<h1 align="center"><img src="site/assets/sky-logo.svg" width="174" alt="Sky"></h1>

<p align="center"><strong>Write code, review pull requests and spend less on your coding agent.</strong></p>
<p align="center"><a href="https://github.com/teo-nex/Sky/releases/latest">Download Sky</a> · <a href="docs/sky-rs-port.md#build-and-install">Install</a> · <a href="docs/pr-review.md">Review a PR</a> · <a href="docs/RESULTS.md">See the numbers</a> · <a href="README.ru.md">Русский</a></p>

**Sky helps AI agents write code and review pull requests.** Connect it over MCP or run `sky-rs` in your terminal. Your main agent decides what to change and whether to accept the result. Sky gives a lower-cost model the files it needs, runs your checks in a separate copy and returns a patch or a review report. Your working tree stays untouched.

## 74.44% lower estimated API cost. Both passed 48 out of 48.

**Teo, the author of Sky, confirmed the savings with no loss of quality on the main 5.0.8 RC4 acceptance checks.** Clean Codex with Astra 6.3 High and the same Codex with Sky and Luna 6 High both scored 100%. Sky cut the estimated cost by at least half in every one of the 48 pairs.

[![Estimated API costs with observed cache hits. Codex solo $1.83584, Codex with Sky $0.46918. Each passed 48 of 48.](site/assets/sky-control.svg)](docs/RESULTS.md)

This prepared test ran 24 familiar tasks in both orders. Prices include the parent, worker and reported cache hits. Summed elapsed time rose 18.51%. On short Click fixes in ordinary Codex, savings were **3.20%**. Both passed 10/10 declared tasks. One Sky fix also changed autocomplete. Counting that extra check brings Sky to 9/10 and solo to 10/10.

[All three comparisons and rates](docs/RESULTS.md) · [Price your own run](docs/BENCHMARKS.md) · [Machine-readable data](research/sky-5.0.8-rc4.json)

## What can I give Sky?

**The author's recommendation is to use Sky for any engineering task with a clear deliverable and a way to check it.** Split larger projects into changes you can accept independently.

| Task | What you get back |
| --- | --- |
| Implement a feature, find a bug or change an API | A patch to the allowed files and the test result |
| Review code or a pull request | Findings tied to a pinned diff, with file, line, impact and reproduction |
| Add tests, port a module or refactor code | The change and a check of the behavior you want to preserve |
| Analyze logs, reconcile a table or check calculations | A script or structured answer tested against the supplied inputs |
| Update docs, build scripts or automation | A finished file and the result of a relevant check |

**Design and 3D** need someone who can see and judge composition, lighting and form. Give the small worker concrete parts such as UI code, dimension checks, an export script or scene validation. Keep final visual decisions with a person or a visual reviewer.

## Why Luna 6?

Astra makes the decisions. Luna reads files, writes code and responds to failing tests. At the rates used in this experiment, one million output tokens cost **$0.50 on Luna and $40 on Astra**. A short receipt lets the main agent make the next decision without repeating the work.

Across the 48 main runs, **Astra cost $0.45361 and Luna cost $0.01557**. The parent produced 3,293 output tokens, down from 20,918. Total tokens across both models fell just 6.47%. Moving work to the cheaper model accounts for much of the difference.

Fresh ChatGPT setups prefer `gpt-6-luna` when listed, then `gpt-6.1-terra`. Select another available worker with `--model`. Your main agent keeps the model you chose. [Providers and setup](docs/sky-rs-port.md#configure-a-check-engine-and-model)

## A first task

> Use Sky to fix the empty filter case in `search.py`. Only that file may change. Pin `test_search.py` as a check input. Run `python3 -B -m unittest test_search`. Show the change and the test result.

1. Give `sky_delegate` a goal, precise paths and a focused check in one call. If a brief already exists, reference it and add only missing constraints.
2. Wait for `SUCCEEDED`. Inspect the changed paths, check results and relevant diff. For a routine fix, stop there. A second full review or a repeat of the same suite spends the budget again.
3. Go deeper for risk, a test gap, a discrepancy or an explicit requirement. Apply only authorized changes. After transfer, check the affected behavior in the target project.

**For [PR review](docs/pr-review.md)** supply a pinned diff as read-only data. Allow one new findings report. Verify the cited lines and impact. Posting comments or changing code requires a separate instruction.

After a disconnect, use `sky_status` or `sky_result` with the original `project` and `request_id`. A fresh ID can spend a second worker budget. [MCP request examples](docs/sky-rs-port.md#delegate-a-task-through-mcp) · [Usage and diagnostics](docs/RUN-DIAGNOSTICS.ru.md)

## Install

[Download the archive and SHA256SUMS](https://github.com/teo-nex/Sky/releases/latest) for your platform. Use a fresh install directory and keep at least 5 GiB free for runs. [macOS, Windows and Linux instructions](docs/sky-rs-port.md#build-and-install)

**macOS on Apple Silicon** · Open a terminal in a directory containing only the downloaded archive and `SHA256SUMS`. These commands verify the archive, install Sky and connect it to Codex.

```sh
ARCHIVE=$(printf '%s\n' sky-native-*-macos-arm64.tar.gz)
SKY="$HOME/.sky-native/bin/sky-rs"
test -f "$ARCHIVE" &&
  SUM=$(shasum -a 256 "$ARCHIVE") && grep -Fxq "$SUM" SHA256SUMS &&
  mkdir sky-package && tar -xzf "$ARCHIVE" -C sky-package &&
  ./sky-package/sky-rs install --prefix "$HOME/.sky-native" &&
  "$SKY" verify &&
  "$SKY" setup --native-sandbox --chatgpt &&
  "$SKY" doctor &&
  "$SKY" agent-config --codex
```

Check that `doctor` reports `"ok": true`. Start a fresh Codex session and look for `sky_delegate`.

In the **5.0.8 source build**, [Codex registration](docs/sky-rs-port.md#configure-a-check-engine-and-model) adds `$sky-info` and a local hook. **Open `/hooks`, review `sky-info-hook` and trust it once.** Mention Sky to load the five-line guide automatically. Try “How can Sky review this PR?” or “Compare my solo and Sky API costs, including cache hits.” You can also call `$sky-info` directly.

For another MCP client, `agent-config` prints settings. Use Docker or Podman on Linux x64 and Docker Desktop for external checks on Windows x64. With [SSH](docs/sky-rs-port.md#try-the-ssh-workflow), leave the project and dependencies on a Linux server. Selected files can reach the model provider. Share only approved data.

## In this branch

**5.0.8** · Give `source_set` a package pattern with a unique string, or let the worker pick one file. Pinned check inputs stay read-only. Thanks to [tohumi](https://github.com/tohumi) for [#94](https://github.com/teo-nex/Sky/pull/94), [#95](https://github.com/teo-nex/Sky/pull/95), [#96](https://github.com/teo-nex/Sky/pull/96) and read caching in [#89](https://github.com/teo-nex/Sky/pull/89). See [Latest](https://github.com/teo-nex/Sky/releases/latest) for the published build.

[Table calculations](docs/sky-rs-port.md#table-calculations) · [Prepare one task](docs/sky-rs-port.md#prepare-a-single-task) · [Local Responses gateway](docs/sky-rs-port.md#local-responses-gateway) · [Cache diagnostics](docs/sky-rs-port.md#chatgpt-cache-diagnostics)

[Platforms](docs/PLATFORMS.md) · [Antigravity](docs/ANTIGRAVITY-TEST.ru.md) · [Architecture](docs/ARCHITECTURE.ru.md) · [Development](docs/DEVELOPMENT.ru.md) · [5.0.2 SSH study](docs/RESEARCH.md) · [Earlier studies](docs/RESEARCH-ARCHIVE.md) · [Report a bug](https://github.com/teo-nex/Sky/issues/new?template=beta-bug.md) · [MPL 2.0](LICENSE)

Preview the [site](site/) with `python3 -m http.server 8080 --bind 127.0.0.1 --directory site` from the repository root and open [localhost](http://127.0.0.1:8080/). [Design assets](docs/DESIGN.md)
