import ts from "typescript";

export type EsmComparisonSite = {
  id: string;
  line: number;
  column: number;
};

export type LogicalOperator = "&&" | "||" | "??";

type Edit = { start: number; end: number; text: string; closingStart?: number };
type BinaryOperator = { kind: "comparison"; op: string } | { kind: "logical"; op: LogicalOperator };
type Mutation =
  | (BinaryOperator & { node: ts.BinaryExpression; start: number })
  | { kind: "negation"; node: ts.PrefixUnaryExpression; start: number }
  | { kind: "boolean"; node: ts.Node; start: number };

const binaryOperators = new Map<ts.SyntaxKind, BinaryOperator>([
  [ts.SyntaxKind.EqualsEqualsEqualsToken, { kind: "comparison", op: "===" }],
  [ts.SyntaxKind.ExclamationEqualsEqualsToken, { kind: "comparison", op: "!==" }],
  [ts.SyntaxKind.LessThanToken, { kind: "comparison", op: "<" }],
  [ts.SyntaxKind.LessThanEqualsToken, { kind: "comparison", op: "<=" }],
  [ts.SyntaxKind.GreaterThanToken, { kind: "comparison", op: ">" }],
  [ts.SyntaxKind.GreaterThanEqualsToken, { kind: "comparison", op: ">=" }],
  [ts.SyntaxKind.AmpersandAmpersandToken, { kind: "logical", op: "&&" }],
  [ts.SyntaxKind.BarBarToken, { kind: "logical", op: "||" }],
  [ts.SyntaxKind.QuestionQuestionToken, { kind: "logical", op: "??" }],
]);

function isConstructorHead(node: ts.Node): boolean {
  let head = node;
  for (;;) {
    const { parent } = head;
    if ((ts.isPropertyAccessExpression(parent) || ts.isElementAccessExpression(parent) ||
      ts.isNonNullExpression(parent) || ts.isExpressionWithTypeArguments(parent)) &&
      parent.expression === head) {
      head = parent;
    } else if (ts.isTaggedTemplateExpression(parent) && parent.tag === head) {
      head = parent;
    } else {
      return ts.isNewExpression(parent) && parent.expression === head;
    }
  }
}

export function instrumentEsmComparisons(
  source: string,
  fileName: string,
  sites: readonly EsmComparisonSite[],
  runtimeUrl: string,
): string {
  if (sites.length === 0) return source;

  const file = ts.createSourceFile(fileName, source, ts.ScriptTarget.Latest, true);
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
  const mutations: (Mutation & { id: string })[] = [];

  function select(start: number, mutation: Mutation | undefined): void {
    const { line, character } = file.getLineAndCharacterOfPosition(start);
    const location = `${line + 1}:${character + 1}`;
    const site = pending.get(location);
    if (site === undefined) return;
    if (mutation === undefined) {
      throw new Error(`${label}:${location}: Unsupported operator for ESM site ${JSON.stringify(site.id)}`);
    }
    mutations.push({ ...mutation, id: site.id });
    pending.delete(location);
  }

  function visit(node: ts.Node): void {
    if (ts.isIdentifier(node)) identifiers.add(node.text);
    if (ts.isBinaryExpression(node)) {
      const start = node.operatorToken.getStart(file);
      const operator = binaryOperators.get(node.operatorToken.kind);
      select(start, operator === undefined ? undefined : { ...operator, node, start });
    } else if (ts.isPrefixUnaryExpression(node) && node.operator === ts.SyntaxKind.ExclamationToken) {
      const start = node.getStart(file);
      select(start, { kind: "negation", node, start });
    } else if ((node.kind === ts.SyntaxKind.TrueKeyword || node.kind === ts.SyntaxKind.FalseKeyword) &&
      !ts.isLiteralTypeNode(node.parent)) {
      const start = node.getStart(file);
      select(start, { kind: "boolean", node, start });
    }
    ts.forEachChild(node, visit);
  }
  visit(file);

  for (const [location, { id }] of pending) {
    throw new Error(`${label}:${location}: No supported ESM mutation site ${JSON.stringify(id)}`);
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
    text: `\nimport * as ${alias} from ${JSON.stringify(runtimeUrl)};\n`,
  }];
  for (const mutation of mutations) {
    const { node, start } = mutation;
    const id = JSON.stringify(mutation.id);
    switch (mutation.kind) {
      case "comparison": {
        const open = node.getStart(file);
        edits.push(
          {
            start: open,
            end: open,
            text: ` ${alias}.compareEsmSite(${id}, ${JSON.stringify(mutation.op)}, (`,
          },
          { start, end: mutation.node.operatorToken.end, text: "), (" },
          { start: node.end, end: node.end, text: "))", closingStart: open },
        );
        break;
      }
      case "logical": {
        const open = node.getStart(file);
        edits.push(
          {
            start: open,
            end: open,
            text: ` ${alias}.logicalValue(${alias}.logicalEsmSite(${id}, ${JSON.stringify(mutation.op)})((`,
          },
          { start, end: mutation.node.operatorToken.end, text: ")) ?? [(" },
          {
            start: node.end,
            end: node.end,
            text: ")])",
            closingStart: open,
          },
        );
        break;
      }
      case "negation":
        edits.push(
          { start, end: start + 1, text: ` ${alias}.negateEsmSite(${id}, (` },
          { start: node.end, end: node.end, text: "))", closingStart: start },
        );
        break;
      case "boolean": {
        const call = `${alias}.booleanEsmSite(${id}, ${node.getText(file)})`;
        edits.push({ start, end: node.end, text: isConstructorHead(node) ? ` (${call})` : ` ${call}` });
        break;
      }
    }
  }

  // Visit order opens outer calls first. At a shared end, close inner calls first.
  edits.sort((a, b) => a.start - b.start || a.end - b.end || (b.closingStart ?? -1) - (a.closingStart ?? -1));
  let result = "";
  let cursor = 0;
  for (const edit of edits) {
    result += source.slice(cursor, edit.start) + edit.text;
    cursor = edit.end;
  }
  return result + source.slice(cursor);
}
