import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import ts from "typescript";

const engine = "src/features/studios/sheets/formulaEngine.ts";
const [baselinePath, candidatePath = engine] = process.argv.slice(2);
if (!baselinePath) {
  throw new Error("Usage: node scripts/perf-sheets.mjs <reference formulaEngine.ts> [candidate formulaEngine.ts]");
}
const [baseline, candidate] = await Promise.all([baselinePath, candidatePath].map(async (file, index) => {
  const source = await readFile(file, "utf8");
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
  });
  return import(`data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}#${index}`);
}));

const workload = [
  ["Amount", "Total", "Share", "Scaled", "Summary"],
  ...Array.from({ length: 240 }, (_, index) => {
    const row = index + 2;
    return [String((index * 17) % 41), "=SUM(A2:A241)", `=A${row}/B${row}`, `=C${row}*100`, `=B${row}+D${row}`];
  }),
];

function recalculate(api, rows) {
  const columns = rows.reduce((max, row) => Math.max(max, row.length), 4);
  if (typeof api.evaluateGrid === "function") return api.evaluateGrid(rows, columns);
  return rows.map((row) => Array.from({ length: columns }, (_, column) => api.evaluateCell(row[column] ?? "", rows)));
}

const fixtures = [
  [["", "=A1", "=COUNT(A1:B1)", "=AVERAGE(A1:B1)", "=A17", "="], [" 42 ", "009", "=CONCAT(A2:B2)"]],
  [["=B1", "=C1", "=A1", "=IFERROR(B1,7)", "=IF(FALSE,A1,42)"]],
  [["=IFERROR(B1,2)+3", "=IFERROR(A1,9)+1", "=B1+A1", "=A1", "=B1"]],
  [["=IFERROR(A1,0)+1", "=A1*4", "=A1", "=IFERROR(B1,100)"]],
  [["=1/0", "=A1+5", "=SQRT(-1)", "=BAD(1)", "=IFERROR(A1,42)", "=ISERROR(C1)"]],
  [["=1e308*1e308", "=A1-1e308", "=SUM(A1:B1)", "=IFERROR(A1,5)"]],
  [["=1.2345678901234", "=A1*100000000000", "=1=1", "=DATE(2024,2,29)", "=B2"], ["x", "y"]],
  [["a", "11"], ["b", "22"], ["=VLOOKUP(\"b\",A1:B2,2,FALSE)", "=INDEX(B1:B2,2)", "=MATCH(\"a\",A1:A2,0)"]],
  [["=SUM(B2:A1)", "2"], ["=SUM(B1:B2)", "3"]],
  [],
  workload,
  workload.map((row, index) => index === 100 ? ["500", ...row.slice(1)] : row),
];

let state = 14392;
function randomIndex(length) {
  state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
  return Math.floor((state / 2 ** 32) * length);
}

function mixedFormula() {
  const address = () => `${"ABCD"[randomIndex(4)]}${randomIndex(3) + 1}`;
  const options = ["", "07", "x", "#N/A!", `=${address()}`, `=IFERROR(${address()},${randomIndex(17)})`,
    `=IF(${address()},${address()},${address()})`, `=SUM(${address()}:${address()})`,
    `=CONCAT(${address()},${address()})`, `=${address()}+${address()}`];
  return options[randomIndex(options.length)];
}

for (let index = 0; index < 100; index++) {
  fixtures.push(Array.from({ length: 3 }, () => Array.from({ length: 4 }, mixedFormula)));
}

for (const [index, rows] of fixtures.entries()) {
  assert.deepEqual(recalculate(candidate, rows), recalculate(baseline, rows), `Different cell output in fixture ${index + 1}`);
}
for (const rows of fixtures.slice(0, 10)) {
  for (const raw of rows.flat()) assert.equal(candidate.evaluateCell(raw, rows), baseline.evaluateCell(raw, rows), raw);
}

const runs = { baseline: [], candidate: [] };
for (let index = 0; index < 8; index++) {
  const order = index % 2 ? ["candidate", "baseline"] : ["baseline", "candidate"];
  for (const key of order) {
    const start = performance.now();
    const values = recalculate(key === "baseline" ? baseline : candidate, workload);
    const elapsed = performance.now() - start;
    assert.equal(values[workload.length - 1][1], values[1][1]);
    runs[key].push(elapsed);
  }
}

const median = (values) => {
  const sorted = [...values].sort((a, b) => a - b);
  return (sorted[3] + sorted[4]) / 2;
};
console.log(JSON.stringify({
  parityFixtures: fixtures.length,
  workloadFormulas: 960,
  medianBaselineMs: median(runs.baseline),
  medianCandidateMs: median(runs.candidate),
  runs,
}, null, 2));
