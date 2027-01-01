---
name: tenkei-visualize
description: Draw a Tenkei history, counterexample or set of runs from its recorded data. Use when the user asks for a timeline, diagram, table or picture of a result, or when an explanation depends on order, hidden state or many histories. Skip for plain fact lookups.
---

# Draw the difference from a record

Write down the one question the picture must answer, in the user's words. "Why did the second reservation succeed?" is a question. "Show the trace" is not, so ask what surprised them.

## Collect the data first

Use a file that a run wrote. Good sources are an ITF trace, the JSON from `tenkei conform`, a saved case under `.tenkei/cases/`, a recording, or `results.json` from `oracle-gaps`. If none exists, run the check or [replay](../tenkei-replay/SKILL.md) the failure. Never fill in a value from memory or from a summary. Check the file for private data before you share a picture of it.

Label every part as **recorded**, **simulated** or **predicted**. Show a step that was never observed as missing, not as unchanged. When you draw a selection of runs, give the total and say how you selected them.

## Choose the smallest form that shows the difference

| Question | Form |
| --- | --- |
| Where did the application leave the model? | A table with one row per step, holding the command, expected and actual observation. Mark the first mismatch. `tenkei conform ... --view` opens this step in Fukan if it is installed. |
| Why did the order matter? | Two timelines on the same axis, one per release order, with one lane per queue or client. Align the events they share. |
| Why did the same screen lead to two results? | One shared state that forks. Put the hidden fact that differs at the start of each branch. |
| Which value was overwritten? | One row per copy of the value, such as database, cache and screen, and one column per step. |
| Which cases does the failure affect? | A grid of the inputs with the outcome in each cell. Mark untested cells. |
| Which code do the laws miss? | The functions in source order with the count of killed, surviving and uncovered mutants. |

Start with a Markdown table or a short Mermaid diagram in the reply. Build a page only when the user asks for one or the data does not fit. Generate a page from the record with a script, keep it in one file with its data, and store both outside tracked files unless the user wants them in the repository.

## Check it before showing it

- The difference is visible without hovering, clicking or reading the caption.
- Failure color appears only on a real violation, and a label says the same thing.
- Three values you pick from the picture match the record, including the first mismatch.

Show it with one sentence on what it answers and one on what it leaves out. A picture does not approve a law. If a decision follows, [explain](../tenkei-explain/SKILL.md) the promise and ask there.
