import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import ts from "typescript";
import { loadTenkei } from "../../npm/dist/npm/node.js";
import { catalog, reference } from "./generated-keys.mjs";

const read = path => JSON.parse(readFileSync(new URL(path, import.meta.url)));
const pkg = "./oss-jsx-deps/node_modules/react-paginate/";
const map = read(pkg + "dist/react-paginate.js.map");
const [{ version, files: [{ file, sha256, groups }] }] = read("./oss-focus.json").subjects;
assert.equal(read(pkg + "package.json").version, version);
assert.equal(file, "react_components/PaginationBoxView.js");
assert.deepEqual(groups.neither, [164, 194, 217, 342, 343]);
const source = map.sourcesContent[map.sources.findIndex(path => path.endsWith("/" + file))];
assert.equal(createHash("sha256").update(source).digest("hex"), sha256);
// The formulas below were transcribed from this exact revision. Updating the
// browser baseline alone must never certify a different implementation.
assert.equal(sha256, "e1753ec16f030b9be7941dde77713a7786a0b931f55f42a5c4c1422fc5c1ce65");

const upstream = reference(file, source);
const edits = catalog(await loadTenkei(), file, source);
const sites = groups.neither.map(number => {
  const { key, position, line, original, replacement } = upstream.find(m => m.number === number);
  const edit = edits.find(e => e.key === key);
  assert.equal(source.slice(position, position + original.length), original);
  assert.equal(Buffer.from(source).subarray(edit.start, edit.end).toString(), edit.original);
  const [left, right] = {
    164: ["backwardJump", "0"],
    194: ["selected", "index"],
    217: ["pageIndex", "this.props.pageCount"],
    342: ["type: 'page'"],
    343: ["index: pageElement.index"],
  }[number];
  if (right) {
    assert.deepEqual([original, replacement], ["<", "<="]);
    assert.equal(edit.original, `${left} < ${right}`);
    assert.equal(edit.replacement, `((${left}) <= (${right}))`);
    assert.equal(edit.start + left.length + 1, Buffer.byteLength(source.slice(0, position)));
  } else {
    assert.deepEqual([original, replacement, edit.original, edit.replacement], [left, "", left, "...{}"]);
    assert.equal(edit.start, Buffer.byteLength(source.slice(0, position)));
  }
  return { number, line, original: edit.original, replacement: edit.replacement };
});

// Check feasibility first, then search for a difference under the contract,
// then require a concrete difference with one precondition relaxed.
function check(model, contract, difference, control) {
  const input = `${model}
    (push)
    (assert ${contract})
    (check-sat)
    (assert ${difference})
    (check-sat)
    (pop)
    (assert ${control})
    (assert ${difference})
    (check-sat)`;
  const result = execFileSync("z3", ["-in"], { input, encoding: "utf8", timeout: 30_000 });
  const answers = result.trim().split(/\s+/);
  assert.deepEqual(answers, ["sat", "unsat", "sat"], input);
  const [feasible, counterexample, controlCounterexample] = answers;
  return { feasible, counterexample, controlCounterexample };
}

// M164. Every break has a predecessor, so index >= 1. The backward
// branch has selected >= index. SMT equality distinguishes signed zeros.
const backward = check(`
  (set-logic QF_FP)
  (declare-const selected Float64)
  (declare-const width Float64)
  (define-fun zero () Float64 (_ +zero 11 53))
  (define-fun jump () Float64 (fp.sub RNE selected width))`,
  "(fp.gt selected zero)",
  "(distinct (ite (fp.lt jump zero) zero jump) (ite (fp.leq jump zero) zero jump))",
  "(and (= selected (_ -zero 11 53)) (= width zero))");

// M194. Scale both sides by two to keep the half-width exact. Treat every
// index that survives the first pass's three continue statements as a
// possible break. Filtering adjacent breaks can only remove candidates.
const direction = check(`
  (set-logic QF_LIA)
  (declare-const n Int)
  (declare-const margin Int)
  (declare-const width Int)
  (declare-const rendered Int)
  (declare-const current Int)
  (declare-const i Int)
  (assert (and (<= 0 width) (< width n) (<= 0 margin)
               (<= 0 rendered) (< rendered n) (<= 0 current) (< current n)
               (< 0 i) (< i n)))
  (define-fun nearEnd () Bool (> (* 2 rendered) (- (* 2 n) width)))
  (define-fun nearStart () Bool (< (* 2 rendered) width))
  (define-fun left2 () Int
    (ite nearEnd (* 2 (- width (- n rendered))) (ite nearStart (* 2 rendered) width)))
  (define-fun right2 () Int (- (* 2 width) left2))
  (define-fun adjusted2 () Int
    (ite (and (= rendered 0) (> width 1)) (- right2 2) right2))
  (assert (and (> (+ i 1) margin) (<= (+ i 1) (- n margin))
               (not (and (>= (* 2 i) (- (* 2 rendered) left2))
                         (<= (* 2 i) (+ (* 2 rendered) adjusted2))))))
  (define-fun forward () Int (ite (>= (+ current width) n) (- n 1) (+ current width)))
  (define-fun back () Int (ite (< current width) 0 (- current width)))`,
  "(= current rendered)",
  "(distinct (< current i) (<= current i))",
  `(and (= n 11) (= margin 1) (= width 3) (= rendered 5) (= current 7) (= i 7)
        (= back 4) (= forward 10))`);

// M217. Check the two loop guards and every call path, including the
// second pass that forwards the index stored by the first pass.
function syntax(text) {
  const tree = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true);
  assert.deepEqual(tree.parseDiagnostics, []);
  const calls = [], loops = [], uses = [], records = [];
  function visit(node) {
    if (ts.isForStatement(node)) loops.push(node.condition.getText());
    if (ts.isCallExpression(node)) {
      const name = node.expression.getText();
      if (["this.ariaLabelBuilder", "this.getPageElement", "createPageView",
           "this.handleBreakClick.bind", "this.getBackwardJump"].includes(name)) {
        calls.push(node.getText());
      }
      if (name === "pagesBreaking.push") {
        const [item] = node.arguments;
        assert.ok(ts.isObjectLiteralExpression(item));
        records.push(item.properties.map(p => p.getText()));
      }
    }
    if (ts.isIdentifier(node) && node.text === "actualPageElement") uses.push(node.parent);
    ts.forEachChild(node, visit);
  }
  visit(tree);
  return { calls, loops, uses, records };
}
const { calls, loops, uses, records } = syntax(source);
assert.deepEqual(loops, ["index < pageCount", "index < pageCount"]);
assert.deepEqual(calls, [
  "this.getBackwardJump()", "this.ariaLabelBuilder(index)", "this.getPageElement(index)", "this.getPageElement(index)",
  "createPageView(index)", "createPageView(index)", "createPageView(index)",
  "this.handleBreakClick.bind(null, index)", "createPageView(pageElement.index)",
]);
const page = ["type: 'page'", "index", "display: createPageView(index)"];
assert.deepEqual(records, [page, page, page, ["type: 'break'", "index", "display: breakView"]]);
const label = check(`
  (set-logic QF_LIA)
  (declare-const n Int)
  (declare-const loopIndex Int)
  (declare-const countAtCall Int)
  (assert (and (<= 0 loopIndex) (< loopIndex n)))`,
  "(= countAtCall n)",
  "(distinct (< loopIndex countAtCall) (<= loopIndex countAtCall))",
  "(and (= n 3) (= loopIndex 2) (= countAtCall 2))");

// M342 and M343. Account for every use, including a possible escape of
// the whole object. Reading the stored index has no side effects on these plain records.
function onlyDisplay([declaration, assignment, access, ...other]) {
  return other.length === 0 && declaration.getText() === "actualPageElement = pageElement" &&
    ts.isBinaryExpression(assignment) && assignment.left.getText() === "actualPageElement" &&
    assignment.operatorToken.kind === ts.SyntaxKind.EqualsToken &&
    ts.isObjectLiteralExpression(assignment.right) &&
    access.getText() === "actualPageElement.display" &&
    access.parent.getText() === "items.push(actualPageElement.display)";
}
assert.ok(onlyDisplay(uses));
const fields = uses[1].right.properties.map(p => p.getText());
assert.deepEqual(fields, [sites[3].original, sites[4].original, "display: createPageView(pageElement.index)"]);
const projection = sites.slice(3).map(({ number, original }) => {
  const field = original.split(":")[0];
  const altered = source.replace("actualPageElement.display", "actualPageElement." + field);
  const control = onlyDisplay(syntax(altered).uses);
  assert.equal(control, false);
  return { number, dropped: field, read: "display", controlPasses: control };
});

const report = {
  version, file, sha256, sites,
  M164: backward, M194: direction, M217: label, projection,
};
if (process.argv.includes("--check")) assert.deepEqual(report, read("./oss-equivalence.json"));
else console.log(JSON.stringify(report, null, 2));
