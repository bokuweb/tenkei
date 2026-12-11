import ts from "typescript";

export type EsmComparisonSite = {
  id: string;
  line: number;
  column: number;
};

type Edit = { start: number; end: number; text: string };

const comparisonOperators = new Map([
  [ts.SyntaxKind.EqualsEqualsEqualsToken, "==="],
  [ts.SyntaxKind.ExclamationEqualsEqualsToken, "!=="],
  [ts.SyntaxKind.LessThanToken, "<"],
  [ts.SyntaxKind.LessThanEqualsToken, "<="],
  [ts.SyntaxKind.GreaterThanToken, ">"],
  [ts.SyntaxKind.GreaterThanEqualsToken, ">="],
]);

export function instrumentEsmComparisons(
  source: string,
  fileName: string,
  sites: readonly EsmComparisonSite[],
  runtimeUrl: string,
): string {
  if (sites.length === 0) return source;

  const file = ts.createSourceFile(fileName, source, ts.ScriptTarget.Latest);
  const label = JSON.stringify(fileName);
  const { parseDiagnostics } = file as ts.SourceFile & {
    parseDiagnostics: readonly ts.DiagnosticWithLocation[];
  };
  const syntaxError = parseDiagnostics[0];
  if (syntaxError) {
    throw new SyntaxError(`${label}: ${ts.flattenDiagnosticMessageText(syntaxError.messageText, "\n")}`);
  }

  const pending = new Map<string, EsmComparisonSite>();
  const ids = new Set<string>();
  for (const site of sites) {
    const { id, line, column } = site;
    if (typeof id !== "string" || id.length === 0 ||
      !Number.isSafeInteger(line) || line < 1 || !Number.isSafeInteger(column) || column < 1) {
      throw new Error(`${label}: Invalid ESM comparison site: ${JSON.stringify(site)}`);
    }
    const location = `${line}:${column}`;
    if (pending.has(location) || ids.has(id)) {
      throw new Error(`${label}:${location}: Duplicate ESM comparison site ${JSON.stringify(id)}`);
    }
    pending.set(location, site);
    ids.add(id);
  }

  const identifiers = new Set<string>();
  const comparisons: { node: ts.BinaryExpression; start: number; op: string; id: string }[] = [];
  function visit(node: ts.Node): void {
    if (ts.isIdentifier(node)) identifiers.add(node.text);
    if (ts.isBinaryExpression(node)) {
      const start = node.operatorToken.getStart(file);
      const { line, character } = file.getLineAndCharacterOfPosition(start);
      const location = `${line + 1}:${character + 1}`;
      const site = pending.get(location);
      if (site !== undefined) {
        const op = comparisonOperators.get(node.operatorToken.kind);
        if (op === undefined) {
          throw new Error(`${label}:${location}: Unsupported operator for ESM comparison site ${JSON.stringify(site.id)}`);
        }
        comparisons.push({ node, start, op, id: site.id });
        pending.delete(location);
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(file);

  for (const [location, { id }] of pending) {
    throw new Error(`${label}:${location}: No comparison operator for ESM site ${JSON.stringify(id)}`);
  }

  let alias = "__tenkeiCompare";
  for (let suffix = 1; identifiers.has(alias); suffix++) alias = `__tenkeiCompare${suffix}`;

  let importAt = ts.getShebang(source)?.length ?? (source.startsWith("\uFEFF") ? 1 : 0);
  for (const statement of file.statements) {
    if (!ts.isExpressionStatement(statement) || !ts.isStringLiteral(statement.expression)) break;
    importAt = statement.end;
  }
  const edits: Edit[] = [{
    start: importAt,
    end: importAt,
    text: `\nimport { compareEsmSite as ${alias} } from ${JSON.stringify(runtimeUrl)};\n`,
  }];
  for (const { node, start, op, id } of comparisons) {
    const open = node.getStart(file);
    edits.push(
      { start: open, end: open, text: ` ${alias}(${JSON.stringify(id)}, ${JSON.stringify(op)}, (` },
      { start, end: node.operatorToken.end, text: "), (" },
      { start: node.end, end: node.end, text: "))" },
    );
  }

  // Outer calls open first. At a shared offset, close the left operand before replacing its parent's operator.
  edits.sort((a, b) => a.start - b.start || a.end - b.end);
  let result = "";
  let cursor = 0;
  for (const edit of edits) {
    result += source.slice(cursor, edit.start) + edit.text;
    cursor = edit.end;
  }
  return result + source.slice(cursor);
}
