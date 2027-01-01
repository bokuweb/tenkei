import type { Candidate } from "./gap-catalog.ts";
import type { ReachedBy } from "./gap-reach.ts";

type Span = { start: number; end: number };
export type Reach = { source: string; regions: Span[]; conditions: Span[]; comparisons: (Span & { left: number })[] };
/** What laws of a passing run reached without a mutant. */
export type Seen = { regions: Set<number>; conditions: Map<number, Set<boolean>>; comparisons: Map<number, { differs: Set<string>; operands: string[] }> };

export type MoreWork = { law: string; before: number; after: number; bound: string };
export type Diagnosis = {
  /** Why a survivor survived. */
  class?: string;
  /** Laws whose observations the mutant changed. */
  changed?: string[];
  /** The only laws that reached the mutant, if their observations differ between two runs without it. */
  unstable?: string[];
  work?: MoreWork;
  /** The condition value that no run saw. */
  wanted?: boolean;
  operands?: string[];
  /** The error of a run that failed without a law. */
  detail?: string;
  /** The tests that failed without a law. */
  by?: string[];
};
export type Gap = Candidate & Diagnosis & { outcome: string; laws: string[] };

const nothing = (): Seen => ({ regions: new Set(), conditions: new Map(), comparisons: new Map() });

/** What each law reached. The key "" holds code that ran outside every law. */
export function seenIn(log: ReachedBy[]) {
  const laws = new Map<string, Seen>();
  for (const [law, entry] of log) {
    const seen = laws.get(law) ?? nothing();
    laws.set(law, seen);
    if (typeof entry === "number") {
      seen.regions.add(entry);
      continue;
    }
    const [kind, index, value] = entry;
    if (kind === "condition") {
      seen.conditions.set(index, (seen.conditions.get(index) ?? new Set()).add(value));
      continue;
    }
    const comparison = seen.comparisons.get(index) ?? { differs: new Set(), operands: [] };
    seen.comparisons.set(index, comparison);
    if (kind === "differs") comparison.differs.add(value);
    else if (comparison.operands.length < 3) comparison.operands.push(value);
  }
  return laws;
}

export function together(parts: Iterable<Seen>): Seen {
  const all = nothing();
  for (const { regions, conditions, comparisons } of parts) {
    for (const index of regions) all.regions.add(index);
    for (const [index, values] of conditions) all.conditions.set(index, new Set([...all.conditions.get(index) ?? [], ...values]));
    for (const [index, { differs, operands }] of comparisons) {
      const known = all.comparisons.get(index);
      all.comparisons.set(index, { differs: new Set([...known?.differs ?? [], ...differs]), operands: [...new Set([...known?.operands ?? [], ...operands])] });
    }
  }
  return all;
}

const same = (a: Span, b: Span) => a.start === b.start && a.end === b.end;

/** Whether a run reached the place of an edit. An authored edit can change code outside the function that holds its text. */
export function reaches(edit: Candidate, reach: Reach | undefined, seen?: Seen) {
  return !reach || !seen || edit.operator === "authored" ||
    reach.regions.every(({ start, end }, i) => seen.regions.has(i) || edit.start < start || end < edit.end);
}

/** The condition that an edit forces, with the value that the edit changes. */
export function forced(edit: Candidate, reach?: Reach) {
  if (!["condition", "if-true", "if-false"].includes(edit.operator)) return;
  const index = reach?.conditions.findIndex(span => same(span, edit)) ?? -1;
  return index < 0 ? undefined : { index, wanted: !(edit.operator === "if-true" || edit.replacement === "true") };
}

/** The comparison that an edit changes, with its new operator. */
function compared(edit: Candidate, reach?: Reach) {
  if (edit.operator !== "binary") return;
  const index = reach?.comparisons.findIndex(span => same(span, edit)) ?? -1;
  if (index < 0) return;
  const left = Buffer.from(edit.original).subarray(0, reach!.comparisons[index].left - edit.start).toString();
  const operator = edit.replacement.slice(left.length + 4).match(/^[!=<>]+/)?.[0];
  return operator ? { index, operator } : undefined;
}

/** Explain a survivor from what the runs without the mutant reached and what the runs with it observed. */
export function diagnose(edit: Candidate, { changed, unstable, work }: Diagnosis, reach: Reach | undefined, seen: (Seen | undefined)[]): Diagnosis {
  if (changed?.length) return { class: "not-judged" };
  if (unstable?.length) return { class: "indeterminate" };
  if (work) return { class: "extra-work" };
  if (edit.note === "dead code") return { class: "dead-code" };
  if (edit.note === "outside annotation") return { class: "outside-annotation" };
  if (seen.every(run => run !== undefined)) {
    const condition = forced(edit, reach);
    if (condition && !seen.some(run => run.conditions.get(condition.index)?.has(condition.wanted))) {
      return { class: "branch-never-taken", wanted: condition.wanted };
    }
    const comparison = compared(edit, reach);
    if (comparison) {
      const runs = seen.flatMap(run => run.comparisons.get(comparison.index) ?? []);
      if (!runs.some(run => run.differs.has(comparison.operator))) {
        return { class: "not-infected", operands: [...new Set(runs.flatMap(run => run.operands))].slice(0, 3) };
      }
      return { class: "not-observed" };
    }
    if (condition) return { class: "not-observed" };
  }
  return { class: ["boolean", "negation"].includes(edit.operator) || edit.operator === "authored" ? "not-observed" : "not-distinguished" };
}

const code = (text: string) => {
  const line = text.replace(/\s+/g, " ").trim();
  const short = line.length > 120 ? line.slice(0, 117) + "..." : line;
  const fence = "`".repeat(1 + Math.max(0, ...Array.from(short.matchAll(/`+/g), run => run[0].length)));
  return fence.length > 1 ? `${fence} ${short} ${fence}` : fence + short + fence;
};
const names = (list: string[] = []) => list.slice(0, 3).map(code).join(", ") || "a law";

/** An input that makes each operator show, when nothing measured whether the value differed. */
function distinguish({ operator, original, replacement, line }: Gap) {
  const observe = ", so that it changes an observation that a law checks.";
  if (operator === "loop-false") return `Add a history that enters the loop on line ${line}${observe}`;
  if (operator === "value-undefined") return `Add a history where the value of the call on line ${line} matters${observe}`;
  if (operator === "field-drop") return `Add a history that reads the property on line ${line}${observe}`;
  if (operator === "delete-call") return `Add a history that needs the effect of the call on line ${line}${observe}`;
  if (operator === "return-undefined") return `Add a history that uses the value returned on line ${line}${observe}`;
  if (operator === "optional-chain") return `Add a history where the object before ${code("?.")} on line ${line} is undefined, so that a plain read throws.`;
  const logical = replacement.match(/\) (&&|\|\|) \(/)?.[1];
  if (operator === "binary" && logical) {
    return `Add a history where the left operand on line ${line} ${original.includes("??") && logical === "&&" ? "is truthy" : "decides the result"}, so that ${code(logical)} gives another value.`;
  }
  return `Add a history where the change on line ${line} gives another result${observe}`;
}

const advice: Record<string, (gap: Gap) => string> = {
  unreached: ({ line }) => `No oracle runs line ${line}. Add a history that does, and a law that checks the result.`,
  "branch-never-taken": ({ line, wanted }) => `The condition on line ${line} was never ${wanted}. Add a history where it is.`,
  "not-infected": ({ operands, line }) => `Both operators gave the same result on line ${line} for every history. Operands seen: ${operands?.length ? operands.map(code).join("; ") : "none"}. Add a history with operands where they differ, such as equal ones.`,
  "not-judged": ({ changed }) => `An observation of ${names(changed)} changed, and no law rejected it. Make a law check that value.`,
  indeterminate: ({ unstable, line }) => `${names(unstable)} observed other values in two runs without the mutant, so a change on line ${line} cannot show. Control the clock, the random seed and the order of concurrent work.`,
  "not-observed": ({ line }) => `The value on line ${line} changed, and no observation did. Observe what depends on it. If the changed code always gives the same result, add a history where it does not.`,
  "extra-work": ({ work }) => `No observation changed, but the evaluations of ${code(work!.law)} rose from ${work!.before} to ${work!.after}. Declare ${code(`work: { ratio: ${work!.bound} }`)} on that property to reject it.`,
  "dead-code": ({ line }) => `No input can show this change, so the code on line ${line} is redundant. Remove it.`,
  "outside-annotation": ({ line }) => `No number shows the change on line ${line}, so the annotation rules out every input that could. Use the value directly, or add a history with text in place of the number.`,
  "not-distinguished": distinguish,
  crashed: ({ detail, by }) => `The code threw in ${names(by)} before a law could judge it: ${code(detail ?? "no message")}. Record the error as an observation, and state the law that decides this input.`,
  "framework-error": ({ detail, by }) => `Only ${names(by)} failed, which checks the oracle and not the code: ${code(detail ?? "no message")}. State the law that this input breaks.`,
  "setup-error": ({ detail }) => `The module failed to load: ${code(detail ?? "no message")}. Load it inside a driver, and check its exports.`,
  "agreement-only-kill": ({ laws }) => `Only ${names(laws)} rejected it, which shows another path and not a wrong result. Check a value that this path produces.`,
  "random-only-kill": ({ laws }) => `Only a random history made ${names(laws)} reject it, and another seed can miss it. Keep that history as a fixed one.`,
  timeout: () => "Give the oracle a history that reaches this code sooner, or bound the run with a law that rejects one that does not end.",
  nondeterministic: () => "Two runs disagreed. Control the clock, the random seed and the order of concurrent work.",
  blocked: () => "Every law that could judge this change fails without a mutant. Fix those laws first.",
  "does-not-apply": () => "The text of this authored mutant must occur exactly once in the source. Update it.",
};

export function adviceFor(gap: Gap) {
  const text = advice[gap.class ?? gap.outcome]?.(gap);
  return text && gap.note === "signed zero" && gap.outcome === "survived" ? text + " Only 0 and -0 can differ here." : text;
}

type Extra = { replay?: string };
export type Report = {
  pkg: string; summary: string; gaps: (Gap & Extra)[]; uncovered: Gap[]; killed: Gap[]; failing: string[]; notes: string[];
  /** The function that holds an edit and the test files that own it. */
  place: (edit: Candidate) => string; owners: (edit: Candidate) => string[];
};

/** Group rows by function, in the order of the source. */
function groups(rows: (Gap & Extra)[], place: Report["place"]) {
  const found = new Map<string, (Gap & Extra)[]>();
  for (const row of rows) found.set(place(row), [...found.get(place(row)) ?? [], row]);
  return [...found];
}

export function renderSummary({ pkg, summary, gaps, uncovered, killed, failing, notes, place, owners }: Report) {
  const change = ({ original, replacement }: Gap) => `${code(original)} to ${code(replacement)}`;
  const line = (gap: Gap & Extra) => [
    `- ${gap.id} at line ${gap.line} (${gap.operator}) ${gap.outcome}${gap.class ? ", " + gap.class : ""}. ${change(gap)}`,
    ...[adviceFor(gap)].flatMap(text => text ? ["  " + text] : []),
    ...(gap.replay ? [`  It ran out of time. Time the next law without the mutant in ${pkg}:\n\n  \`\`\`sh\n  ${gap.replay}\n  \`\`\``] : []),
  ].join("\n");
  const laws = new Map<string, number>();
  for (const { laws: rejected } of killed) for (const law of rejected) laws.set(law, (laws.get(law) ?? 0) + 1);
  const section = (title: string, lines: string[]) => lines.length ? ["## " + title, "", ...lines, ""] : [];
  return ["# Tenkei mutation check", "", summary, "",
    ...section("Laws that fail without a mutant", failing),
    ...section("Notes", notes),
    ...section("Gaps", groups(gaps, place).flatMap(([name, rows], index) => {
      const files = owners(rows[0]);
      return [...(index ? [""] : []), `### ${name}`, "", ...(files.length ? [`Owners: ${files.join(", ")}`, ""] : []), ...rows.map(line)];
    })),
    ...section("Uncovered code", uncovered.length ? ["No owns entry lists this code.", "",
      ...uncovered.map(gap => `- ${gap.id} at line ${gap.line} (${gap.operator}) ${change(gap)}`)] : []),
    ...section("Mutants by the law that rejected them first", laws.size ? ["| Law | Mutants |", "| --- | --- |",
      ...[...laws].sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1)).map(([law, count]) => `| ${law.replaceAll("|", "\\|").replace(/\s+/g, " ")} | ${count} |`)] : []),
  ].join("\n");
}
