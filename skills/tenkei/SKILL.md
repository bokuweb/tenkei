---
name: tenkei
description: Route a Tenkei request to the right skill. Use when the user invokes $tenkei or has one specific need, such as setup, a regression test, replay, a model check, a Rust proof or review. To develop or verify a whole change with Tenkei, use tenkei-mode.
---

# Tenkei

Take the user's goal through verification. Choose the next check yourself. Do not require the user to pick a skill, backend or proof tool.

## Start from the request

Read local instructions and inspect the relevant change, tests, saved failures and project commands. With only `$tenkei`, use the current diff or a failing check as the subject. If neither exists, run an existing focused check and explain what it covers. If there is no target or existing check, use setup for a disposable first run. Ask for a concrete rule only when the project cannot supply one.

Identify a public behavior and a short sequence that would expose a wrong implementation. Take expectations from the contract, a reviewed example or an independent model. Label inferred rules as hypotheses. Preserve the user's scope, especially for review-only requests.

## Choose the next action

Read the linked instructions for the relevant action and carry it out. Follow another link only as the evidence calls for it. Resolve links relative to this file. The sibling skills ship together. If one is missing, use the matching Tenkei checkout or installed package's `skills/` directory.

| Signal | Action |
| --- | --- |
| The user asks to build or verify a change with Tenkei and names no single check | Run [Tenkei mode](../tenkei-mode/SKILL.md), which covers every layer. The rows below are for narrower requests. |
| A failure, recording, seed or counterexample already exists | [Replay](../tenkei-replay/SKILL.md) the original input first. Preserve the first divergence. |
| A required runtime or first check is missing | [Set up](../tenkei-setup/SKILL.md) the missing piece, then resume the original task. |
| The rule is uncertain | [Explore](../tenkei-explore/SKILL.md) two contrasting histories before encoding an expectation. |
| A feature, fix or refactor has a known contract | [Design](../tenkei-design/SKILL.md) a focused check around the public API. Reuse an existing one when it distinguishes the defect. |
| The question concerns reachable states, interleavings or invariants | [Model in Quint](../tenkei-quint/SKILL.md) and replay relevant histories against the implementation. |
| A Rust implementation needs a proof or bounded analysis | [Choose a proof target](../tenkei-prove/SKILL.md) and check the exact function, assumptions and bounds. |
| The user requests review | [Review](../tenkei-review/SKILL.md) the change. For existing findings, [evaluate them](../tenkei-evaluate-review/SKILL.md) against the original revision. |
| The user asks what a law or result means, or must approve a new or changed law | [Explain](../tenkei-explain/SKILL.md) the promise before asking for a decision. |
| The user wants a picture, or the order of events is hard to follow in text | [Draw](../tenkei-visualize/SKILL.md) it from the recorded data. |
| The user is also running pstack poteto-mode on stateful behavior | Apply [the poteto integration](../tenkei-poteto/SKILL.md) before edits and at verification. Keep the existing orchestration. |

## Close the loop

For a fix, reproduce the failure before editing when possible. For a new rule, show a case the check rejects. Run the same history with fresh state after the change. For example, retry an order and check both responses and the number of writes. A final balance alone can miss a duplicate effect.

Keep reviewed fixtures and baselines intact. Inspect lost histories before accepting a regenerated manifest. If a tool is unavailable, run the strongest applicable local check and identify the remaining gap.

Return the rule, runnable command or replay input, decisive observation and limits. Distinguish a replay, sampled histories, bounded model checking and proof of a specific implementation. A passing model alone says nothing about which driver was exercised.
