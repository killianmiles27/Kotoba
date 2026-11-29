/**
 * Pure TypeScript spreadsheet formula evaluator (MIT).
 *
 * Supports:
 * - Cell references (`A1`, `B2`) and ranges (`B2:B6`)
 * - Functions: SUM, AVERAGE, AVG, MIN, MAX, COUNT, ROUND, IF,
 *   VLOOKUP, HLOOKUP, INDEX, MATCH, SUMIF, COUNTIF, AVERAGEIF,
 *   MEDIAN, STDEV, ABS, SQRT, POWER, CONCAT, CONCATENATE, LEFT, RIGHT,
 *   LEN, UPPER, LOWER, TRIM, TODAY, IFERROR
 * - Arithmetic (+, -, *, /, parentheses) and comparisons (<, >, <=, >=, =, <>)
 * - Safe error handling: #REF!, #DIV/0!, #ERR!, #N/A!, #NUM! (including cycle detection)
 */

export function colIndexToLetter(idx: number): string {
  if (!Number.isFinite(idx) || idx < 0) {
    return "";
  }
  let n = Math.trunc(idx);
  let out = "";
  do {
    out = String.fromCharCode(65 + (n % 26)) + out;
    n = Math.floor(n / 26) - 1;
  } while (n >= 0);
  return out;
}

function letterToColIndex(letters: string): number {
  const upper = letters.toUpperCase();
  let n = 0;
  for (const ch of upper) {
    n = n * 26 + (ch.charCodeAt(0) - 64);
  }
  return n - 1;
}

function parseCellRef(ref: string): { col: number; row: number } {
  const m = /^([A-Za-z]+)(\d+)$/.exec(ref.trim());
  if (!m) {
    throw new EvalError("#REF!");
  }
  const col = letterToColIndex(m[1]);
  const row = Number.parseInt(m[2], 10) - 1;
  if (col < 0 || row < 0) {
    throw new EvalError("#REF!");
  }
  return { col, row };
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

class EvalError extends Error {
  readonly code: string;
  constructor(code: string) {
    super(code);
    this.code = code;
  }
}

// ---------------------------------------------------------------------------
// Tokenizer
// ---------------------------------------------------------------------------

type Token =
  | { type: "number"; value: number }
  | { type: "ident"; value: string }
  | { type: "cell"; value: string }
  | { type: "string"; value: string }
  | { type: "op"; value: string }
  | { type: "lparen" }
  | { type: "rparen" }
  | { type: "comma" }
  | { type: "colon" }
  | { type: "eof" };

function tokenize(formula: string): Token[] {
  const tokens: Token[] = [];
  let i = 0;
  while (i < formula.length) {
    const ch = formula[i];
    if (ch === " " || ch === "\t" || ch === "\r" || ch === "\n") {
      i += 1;
      continue;
    }
    if ((ch >= "0" && ch <= "9") || (ch === "." && formula[i + 1] >= "0" && formula[i + 1] <= "9")) {
      let j = i;
      while (j < formula.length && ((formula[j] >= "0" && formula[j] <= "9") || formula[j] === ".")) {
        j += 1;
      }
      // exponent
      if (formula[j] === "e" || formula[j] === "E") {
        let k = j + 1;
        if (formula[k] === "+" || formula[k] === "-") k += 1;
        if (formula[k] >= "0" && formula[k] <= "9") {
          j = k;
          while (j < formula.length && formula[j] >= "0" && formula[j] <= "9") j += 1;
        }
      }
      const raw = formula.slice(i, j);
      const value = Number(raw);
      if (!Number.isFinite(value) && raw.trim() !== "Infinity") {
        // Keep as NaN -> will error later; but tokenize ok
      }
      tokens.push({ type: "number", value });
      i = j;
      continue;
    }
    if (ch === '"') {
      let j = i + 1;
      let s = "";
      let closed = false;
      while (j < formula.length) {
        if (formula[j] === '"') {
          if (formula[j + 1] === '"') {
            s += '"';
            j += 2;
          } else {
            closed = true;
            j += 1;
            break;
          }
        } else {
          s += formula[j];
          j += 1;
        }
      }
      if (!closed) throw new EvalError("#ERR!");
      tokens.push({ type: "string", value: s });
      i = j;
      continue;
    }
    if ((ch >= "A" && ch <= "Z") || (ch >= "a" && ch <= "z")) {
      let j = i;
      while (j < formula.length && ((formula[j] >= "A" && formula[j] <= "Z") || (formula[j] >= "a" && formula[j] <= "z"))) {
        j += 1;
      }
      const letters = formula.slice(i, j);
      let k = j;
      while (k < formula.length && formula[k] >= "0" && formula[k] <= "9") {
        k += 1;
      }
      if (k > j) {
        // Has digits -> cell reference
        const ref = formula.slice(i, k);
        tokens.push({ type: "cell", value: ref });
        i = k;
      } else {
        tokens.push({ type: "ident", value: letters });
        i = j;
      }
      continue;
    }
    if (ch === "(") {
      tokens.push({ type: "lparen" });
      i += 1;
      continue;
    }
    if (ch === ")") {
      tokens.push({ type: "rparen" });
      i += 1;
      continue;
    }
    if (ch === ",") {
      tokens.push({ type: "comma" });
      i += 1;
      continue;
    }
    if (ch === ":") {
      tokens.push({ type: "colon" });
      i += 1;
      continue;
    }
    if (ch === "+" || ch === "-" || ch === "*" || ch === "/") {
      tokens.push({ type: "op", value: ch });
      i += 1;
      continue;
    }
    if (ch === "<" || ch === ">" || ch === "=") {
      if (formula[i + 1] === "=") {
        tokens.push({ type: "op", value: ch + "=" });
        i += 2;
      } else if (ch === "<" && formula[i + 1] === ">") {
        tokens.push({ type: "op", value: "<>" });
        i += 2;
      } else {
        tokens.push({ type: "op", value: ch });
        i += 1;
      }
      continue;
    }
    if (ch === "!") {
      throw new EvalError("#ERR!");
    }
    // Unknown character
    throw new EvalError("#ERR!");
  }
  tokens.push({ type: "eof" });
  return tokens;
}

// ---------------------------------------------------------------------------
// AST
// ---------------------------------------------------------------------------

type Node =
  | { kind: "number"; value: number }
  | { kind: "string"; value: string }
  | { kind: "cell"; col: number; row: number }
  | { kind: "range"; start: { col: number; row: number }; end: { col: number; row: number } }
  | { kind: "unary"; op: "-" | "+"; expr: Node }
  | { kind: "binary"; op: string; left: Node; right: Node }
  | { kind: "call"; name: string; args: Node[] };

const COMPARISON_OPS = new Set(["=", "<>", "<=", ">=", "<", ">"]);

class Parser {
  private pos = 0;
  constructor(private tokens: Token[]) {}

  private peek(offset = 0): Token {
    return this.tokens[Math.min(this.pos + offset, this.tokens.length - 1)];
  }
  private advance(): Token {
    const t = this.tokens[this.pos];
    if (this.pos < this.tokens.length - 1) this.pos += 1;
    return t;
  }
  private expect(type: Token["type"]): Token {
    const t = this.peek();
    if (t.type !== type) throw new EvalError("#ERR!");
    return this.advance();
  }

  parseExpression(): Node {
    return this.parseComparison();
  }

  private parseComparison(): Node {
    let left = this.parseAdditive();
    while (this.peek().type === "op") {
      const tok = this.peek() as { type: "op"; value: string };
      if (!COMPARISON_OPS.has(tok.value)) break;
      this.advance();
      const right = this.parseAdditive();
      left = { kind: "binary", op: tok.value, left, right };
    }
    return left;
  }

  private parseAdditive(): Node {
    let left = this.parseMultiplicative();
    while (this.peek().type === "op") {
      const tok = this.peek() as { type: "op"; value: string };
      if (tok.value !== "+" && tok.value !== "-") break;
      this.advance();
      const right = this.parseMultiplicative();
      left = { kind: "binary", op: tok.value, left, right };
    }
    return left;
  }

  private parseMultiplicative(): Node {
    let left = this.parseUnary();
    while (this.peek().type === "op") {
      const tok = this.peek() as { type: "op"; value: string };
      if (tok.value !== "*" && tok.value !== "/") break;
      this.advance();
      const right = this.parseUnary();
      left = { kind: "binary", op: tok.value, left, right };
    }
    return left;
  }

  private parseUnary(): Node {
    const t = this.peek();
    if (t.type === "op" && (t.value === "-" || t.value === "+")) {
      const op = t.value as "-" | "+";
      this.advance();
      const expr = this.parseUnary();
      return { kind: "unary", op, expr };
    }
    return this.parsePrimary();
  }

  private parsePrimary(): Node {
    const t = this.peek();
    if (t.type === "number") {
      this.advance();
      return { kind: "number", value: t.value };
    }
    if (t.type === "string") {
      this.advance();
      return { kind: "string", value: t.value };
    }
    if (t.type === "cell") {
      // range?
      if (this.peek(1).type === "colon" && this.peek(2).type === "cell") {
        const first = (this.advance() as { type: "cell"; value: string }).value;
        this.advance(); // colon
        const second = (this.advance() as { type: "cell"; value: string }).value;
        return { kind: "range", start: parseCellRef(first), end: parseCellRef(second) };
      }
      this.advance();
      const ref = parseCellRef(t.value);
      return { kind: "cell", col: ref.col, row: ref.row };
    }
    if (t.type === "ident") {
      const name = t.value.toUpperCase();
      // Bare boolean literals (TRUE / FALSE) are valid atoms, e.g.
      // VLOOKUP(...,FALSE) or IF(TRUE,...)
      if ((name === "TRUE" || name === "FALSE") && this.peek(1).type !== "lparen") {
        this.advance();
        return { kind: "string", value: name };
      }
      // Must be followed by '('
      if (this.peek(1).type !== "lparen") {
        throw new EvalError("#ERR!");
      }
      this.advance(); // ident
      this.advance(); // '('
      const args: Node[] = [];
      if (this.peek().type !== "rparen") {
        for (;;) {
          // arg may be range; parseExpression handles cell:cell via parsePrimary
          args.push(this.parseExpression());
          if (this.peek().type === "comma") {
            this.advance();
            continue;
          }
          break;
        }
      }
      this.expect("rparen");
      return { kind: "call", name, args };
    }
    if (t.type === "lparen") {
      this.advance();
      const inner = this.parseExpression();
      this.expect("rparen");
      return inner;
    }
    throw new EvalError("#ERR!");
  }

  parse(): Node {
    const node = this.parseExpression();
    if (this.peek().type !== "eof") throw new EvalError("#ERR!");
    return node;
  }
}

// ---------------------------------------------------------------------------
// Evaluation
// ---------------------------------------------------------------------------

type Value = number | string | boolean;

// Optional batch state for one evaluateGrid call. The memo is attached to
// that call's visited set and threaded by reference, so nothing is kept in
// module-level state after the call returns. Each cell is evaluated at most
// once per grid when acyclic, turning chain/range re-evaluation from
// quadratic/exponential into linear. Memoised results are only used when
// no cycle was traversed: reference semantics evaluate each top-level raw
// formula independently, so an IFERROR cycle can vary with the entry point.
// sawCycle records a visited re-entry; evaluateGrid then bails to the old
// per-cell path and discards the batch.
interface BatchContext {
  memo: Map<string, Value>;
  memoErrors: Map<string, string>;
  sawCycle: boolean;
}
type BatchVisited = Set<string> & { batch?: BatchContext };

function batchOf(visited: Set<string>): BatchContext | undefined {
  return (visited as BatchVisited).batch;
}

function makeBatchVisited(): BatchVisited {
  const visited = new Set<string>() as BatchVisited;
  visited.batch = { memo: new Map(), memoErrors: new Map(), sawCycle: false };
  return visited;
}

function isErrorCode(s: string): boolean {
  return s === "#REF!" || s === "#DIV/0!" || s === "#ERR!" || s.startsWith("#");
}

function toNumber(value: Value): number {
  if (typeof value === "number") return value;
  if (typeof value === "boolean") return value ? 1 : 0;
  const t = value.trim();
  if (t === "") return 0;
  if (isErrorCode(t)) throw new EvalError(t.startsWith("#") ? t : "#ERR!");
  const n = Number(t);
  if (Number.isFinite(n)) return n;
  throw new EvalError("#ERR!");
}

function tryToNumber(value: Value): number | null {
  if (typeof value === "number") return value;
  if (typeof value === "boolean") return value ? 1 : 0;
  const t = value.trim();
  if (t === "") return null;
  if (isErrorCode(t)) return null;
  const n = Number(t);
  return Number.isFinite(n) ? n : null;
}

function evalCellValue(col: number, row: number, rows: string[][], visited: Set<string>): Value {
  const key = `${col}:${row}`;
  const batch = batchOf(visited);
  if (visited.has(key)) {
    if (batch) batch.sawCycle = true;
    throw new EvalError("#REF!");
  }
  if (batch) {
    if (batch.memo.has(key)) return batch.memo.get(key) as Value;
    if (batch.memoErrors.has(key)) throw new EvalError(batch.memoErrors.get(key) as string);
  }
  if (row < 0 || col < 0 || row >= rows.length) {
    throw new EvalError("#REF!");
  }
  const rowArr = rows[row] ?? [];
  if (col >= rowArr.length) {
    throw new EvalError("#REF!");
  }
  const raw = rowArr[col] ?? "";
  if (raw === "") {
    if (batch) batch.memo.set(key, "");
    return "";
  }
  if (!raw.startsWith("=")) {
    if (batch) batch.memo.set(key, raw);
    return raw;
  }
  visited.add(key);
  try {
    const tokens = tokenize(raw.slice(1));
    const ast = new Parser(tokens).parse();
    const value = evalNode(ast, rows, visited);
    if (batch) batch.memo.set(key, value);
    return value;
  } catch (e) {
    if (batch && e instanceof EvalError) batch.memoErrors.set(key, e.code);
    throw e;
  } finally {
    visited.delete(key);
  }
}

function expandNumeric(node: Node, rows: string[][], visited: Set<string>): number[] {
  if (node.kind === "range") {
    const r0 = Math.min(node.start.row, node.end.row);
    const r1 = Math.max(node.start.row, node.end.row);
    const c0 = Math.min(node.start.col, node.end.col);
    const c1 = Math.max(node.start.col, node.end.col);
    const out: number[] = [];
    for (let r = r0; r <= r1; r += 1) {
      for (let c = c0; c <= c1; c += 1) {
        // Out-of-bounds inside range: treat as empty (ignore) rather than #REF!
        if (r >= rows.length) continue;
        const rowArr = rows[r] ?? [];
        if (c >= rowArr.length) continue;
        let v: Value;
        try {
          v = evalCellValue(c, r, rows, visited);
        } catch (e) {
          // Propagate only ref/div errors that are truly invalid refs?
          // Cycle or explicit error inside range should propagate.
          throw e;
        }
        if (v === "") continue;
        const n = tryToNumber(v);
        if (n !== null) out.push(n);
      }
    }
    return out;
  }
  if (node.kind === "cell") {
    const v = evalCellValue(node.col, node.row, rows, visited);
    if (v === "") return [];
    const n = tryToNumber(v);
    return n !== null ? [n] : [];
  }
  const v = evalNode(node, rows, visited);
  if (v === "") return [];
  const n = tryToNumber(v);
  return n !== null ? [n] : [];
}

function evalNode(node: Node, rows: string[][], visited: Set<string>): Value {
  switch (node.kind) {
    case "number":
      return node.value;
    case "string":
      return node.value;
    case "cell":
      return evalCellValue(node.col, node.row, rows, visited);
    case "range":
      throw new EvalError("#ERR!");
    case "unary": {
      const n = toNumber(evalNode(node.expr, rows, visited));
      return node.op === "-" ? -n : n;
    }
    case "binary": {
      const op = node.op;
      if (COMPARISON_OPS.has(op)) {
        const left = evalNode(node.left, rows, visited);
        const right = evalNode(node.right, rows, visited);
        const ln = tryToNumber(left);
        const rn = tryToNumber(right);
        if (ln !== null && rn !== null) {
          switch (op) {
            case "=": return ln === rn;
            case "<>": return ln !== rn;
            case "<=": return ln <= rn;
            case ">=": return ln >= rn;
            case "<": return ln < rn;
            case ">": return ln > rn;
          }
        }
        const ls = String(left);
        const rs = String(right);
        switch (op) {
          case "=": return ls === rs;
          case "<>": return ls !== rs;
          case "<=": return ls <= rs;
          case ">=": return ls >= rs;
          case "<": return ls < rs;
          case ">": return ls > rs;
        }
        throw new EvalError("#ERR!");
      }
      const left = toNumber(evalNode(node.left, rows, visited));
      const right = toNumber(evalNode(node.right, rows, visited));
      switch (op) {
        case "+":
          return left + right;
        case "-":
          return left - right;
        case "*":
          return left * right;
        case "/":
          if (right === 0) throw new EvalError("#DIV/0!");
          return left / right;
        default:
          throw new EvalError("#ERR!");
      }
    }
    case "call": {
      return evalCall(node.name, node.args, rows, visited);
    }
  }
}

// ---------------------------------------------------------------------------
// Extended helpers (lookup / conditional / text / stats)
// ---------------------------------------------------------------------------

function valueToText(v: Value): string {
  if (typeof v === "boolean") return v ? "TRUE" : "FALSE";
  if (typeof v === "number") {
    if (!Number.isFinite(v)) throw new EvalError("#DIV/0!");
    const rounded = Math.round(v * 1e10) / 1e10;
    if (Object.is(rounded, -0)) return "0";
    if (Number.isInteger(rounded)) return String(rounded);
    return String(parseFloat(rounded.toFixed(10)));
  }
  return v;
}

function isTruthyValue(v: Value): boolean {
  if (typeof v === "boolean") return v;
  if (typeof v === "number") return v !== 0;
  const n = tryToNumber(v);
  if (n !== null) return n !== 0;
  const t = String(v).trim().toLowerCase();
  if (t === "true") return true;
  if (t === "false") return false;
  if (t === "") return false;
  return true;
}

function lookupEquals(a: Value, b: Value): boolean {
  const an = tryToNumber(a);
  const bn = tryToNumber(b);
  if (an !== null && bn !== null) return an === bn;
  if (a === "" && b === "") return true;
  return String(a).toLowerCase() === String(b).toLowerCase();
}

function lookupLessThan(a: Value, b: Value): boolean {
  const an = tryToNumber(a);
  const bn = tryToNumber(b);
  if (an !== null && bn !== null) return an < bn;
  return String(a).toLowerCase() < String(b).toLowerCase();
}

function lookupGreaterThan(a: Value, b: Value): boolean {
  const an = tryToNumber(a);
  const bn = tryToNumber(b);
  if (an !== null && bn !== null) return an > bn;
  return String(a).toLowerCase() > String(b).toLowerCase();
}

function wildcardToRegExp(pattern: string): RegExp {
  let out = "^";
  for (const ch of pattern) {
    if (ch === "*") out += ".*";
    else if (ch === "?") out += ".";
    else if (".+^${}()|[]\\".includes(ch)) out += "\\" + ch;
    else out += ch;
  }
  out += "$";
  return new RegExp(out, "i");
}

function matchesCriteria(cell: Value, criteria: Value): boolean {
  if (typeof criteria === "number") {
    const n = tryToNumber(cell);
    return n !== null && n === criteria;
  }
  if (typeof criteria === "boolean") {
    return cell === criteria || String(cell).toLowerCase() === String(criteria).toLowerCase();
  }
  const raw = String(criteria).trim();
  if (raw === "") return cell === "";
  let op = "=";
  let pattern = raw;
  if (raw.startsWith(">=") || raw.startsWith("<=") || raw.startsWith("<>") || raw.startsWith("!=")) {
    op = raw.startsWith("!=") ? "<>" : raw.slice(0, 2);
    pattern = raw.slice(2).trim();
  } else if (raw[0] === "=" || raw[0] === "<" || raw[0] === ">") {
    op = raw[0];
    pattern = raw.slice(1).trim();
  }
  if (pattern === "" && op === "=") return cell === "";
  const patNum = pattern === "" ? null : Number(pattern);
  const patternIsNumeric =
    pattern !== "" &&
    patNum !== null &&
    Number.isFinite(patNum) &&
    /^-?\d+(\.\d+)?([eE][+-]?\d+)?$/.test(pattern);
  const cellNum = tryToNumber(cell);
  if (patternIsNumeric && cellNum !== null) {
    const pn = patNum as number;
    switch (op) {
      case "=":
        return cellNum === pn;
      case "<>":
        return cellNum !== pn;
      case "<":
        return cellNum < pn;
      case "<=":
        return cellNum <= pn;
      case ">":
        return cellNum > pn;
      case ">=":
        return cellNum >= pn;
    }
  }
  const hay = String(cell);
  if (pattern.includes("*") || pattern.includes("?")) {
    const re = wildcardToRegExp(pattern);
    const matched = re.test(hay);
    if (op === "=") return matched;
    if (op === "<>") return !matched;
    const loHay = hay.toLowerCase();
    const loPat = pattern.toLowerCase();
    switch (op) {
      case "<":
        return loHay < loPat;
      case "<=":
        return loHay <= loPat;
      case ">":
        return loHay > loPat;
      case ">=":
        return loHay >= loPat;
    }
    return matched;
  }
  const loHay = hay.toLowerCase();
  const loPat = pattern.toLowerCase();
  switch (op) {
    case "=":
      return loHay === loPat;
    case "<>":
      return loHay !== loPat;
    case "<":
      return loHay < loPat;
    case "<=":
      return loHay <= loPat;
    case ">":
      return loHay > loPat;
    case ">=":
      return loHay >= loPat;
    default:
      return loHay === loPat;
  }
}

function expandRangeGrid(node: Node, rows: string[][], visited: Set<string>): Value[][] {
  if (node.kind === "range") {
    const r0 = Math.min(node.start.row, node.end.row);
    const r1 = Math.max(node.start.row, node.end.row);
    const c0 = Math.min(node.start.col, node.end.col);
    const c1 = Math.max(node.start.col, node.end.col);
    const grid: Value[][] = [];
    for (let r = r0; r <= r1; r += 1) {
      const rowArr = rows[r] ?? [];
      const outRow: Value[] = [];
      for (let c = c0; c <= c1; c += 1) {
        if (r >= rows.length || c >= rowArr.length) {
          outRow.push("");
        } else {
          outRow.push(evalCellValue(c, r, rows, visited));
        }
      }
      grid.push(outRow);
    }
    return grid;
  }
  if (node.kind === "cell") {
    return [[evalCellValue(node.col, node.row, rows, visited)]];
  }
  return [[evalNode(node, rows, visited)]];
}

function flattenGrid(grid: Value[][]): Value[] {
  const out: Value[] = [];
  for (const row of grid) for (const v of row) out.push(v);
  return out;
}

function getCriteriaValue(node: Node, rows: string[][], visited: Set<string>): Value {
  if (node.kind === "range") {
    const g = expandRangeGrid(node, rows, visited);
    return g[0]?.[0] ?? "";
  }
  return evalNode(node, rows, visited);
}

function evalCall(name: string, args: Node[], rows: string[][], visited: Set<string>): Value {
  switch (name) {
    case "SUM": {
      let sum = 0;
      for (const a of args) {
        for (const n of expandNumeric(a, rows, visited)) sum += n;
      }
      return sum;
    }
    case "AVERAGE":
    case "AVG": {
      const vals: number[] = [];
      for (const a of args) vals.push(...expandNumeric(a, rows, visited));
      if (vals.length === 0) throw new EvalError("#DIV/0!");
      return vals.reduce((a, b) => a + b, 0) / vals.length;
    }
    case "MIN": {
      const vals: number[] = [];
      for (const a of args) vals.push(...expandNumeric(a, rows, visited));
      if (vals.length === 0) return 0;
      return Math.min(...vals);
    }
    case "MAX": {
      const vals: number[] = [];
      for (const a of args) vals.push(...expandNumeric(a, rows, visited));
      if (vals.length === 0) return 0;
      return Math.max(...vals);
    }
    case "COUNT": {
      let count = 0;
      for (const a of args) count += expandNumeric(a, rows, visited).length;
      return count;
    }
    case "ROUND": {
      if (args.length < 1 || args.length > 2) throw new EvalError("#ERR!");
      const value = toNumber(evalNode(args[0], rows, visited));
      const digits = args.length === 2 ? Math.trunc(toNumber(evalNode(args[1], rows, visited))) : 0;
      const factor = Math.pow(10, digits);
      return Math.round(value * factor) / factor;
    }
    case "IF": {
      if (args.length < 2 || args.length > 3) throw new EvalError("#ERR!");
      const cond = evalNode(args[0], rows, visited);
      let truthy: boolean;
      if (typeof cond === "boolean") truthy = cond;
      else if (typeof cond === "number") truthy = cond !== 0;
      else {
        const t = cond.trim();
        if (t === "") truthy = false;
        else {
          const n = tryToNumber(cond);
          truthy = n !== null ? n !== 0 : true;
        }
      }
      if (truthy) return evalNode(args[1], rows, visited);
      return args.length === 3 ? evalNode(args[2], rows, visited) : "";
    }
    case "IFERROR": {
      if (args.length !== 2) throw new EvalError("#ERR!");
      try {
        return evalNode(args[0], rows, visited);
      } catch (e) {
        if (e instanceof EvalError) return evalNode(args[1], rows, visited);
        throw e;
      }
    }
    case "VLOOKUP": {
      if (args.length < 3 || args.length > 4) throw new EvalError("#ERR!");
      const lookup = evalNode(args[0], rows, visited);
      const grid = expandRangeGrid(args[1], rows, visited);
      const colIdx = Math.trunc(toNumber(evalNode(args[2], rows, visited))) - 1;
      const width = grid[0]?.length ?? 0;
      if (colIdx < 0 || colIdx >= width || grid.length === 0) throw new EvalError("#REF!");
      const approx = args.length === 4 ? isTruthyValue(evalNode(args[3], rows, visited)) : false;
      if (approx) {
        let best = -1;
        for (let i = 0; i < grid.length; i += 1) {
          const cell = grid[i]?.[0] ?? "";
          if (lookupEquals(cell, lookup) || lookupLessThan(cell, lookup)) best = i;
          else if (lookupGreaterThan(cell, lookup)) break;
        }
        if (best === -1) throw new EvalError("#N/A!");
        return grid[best]?.[colIdx] ?? "";
      }
      for (let i = 0; i < grid.length; i += 1) {
        if (lookupEquals(grid[i]?.[0] ?? "", lookup)) return grid[i]?.[colIdx] ?? "";
      }
      throw new EvalError("#N/A!");
    }
    case "HLOOKUP": {
      if (args.length < 3 || args.length > 4) throw new EvalError("#ERR!");
      const lookup = evalNode(args[0], rows, visited);
      const grid = expandRangeGrid(args[1], rows, visited);
      const rowIdx = Math.trunc(toNumber(evalNode(args[2], rows, visited))) - 1;
      const height = grid.length;
      if (rowIdx < 0 || rowIdx >= height || (grid[0]?.length ?? 0) === 0) throw new EvalError("#REF!");
      const approx = args.length === 4 ? isTruthyValue(evalNode(args[3], rows, visited)) : false;
      const header = grid[0] ?? [];
      if (approx) {
        let best = -1;
        for (let c = 0; c < header.length; c += 1) {
          const cell = header[c] ?? "";
          if (lookupEquals(cell, lookup) || lookupLessThan(cell, lookup)) best = c;
          else if (lookupGreaterThan(cell, lookup)) break;
        }
        if (best === -1) throw new EvalError("#N/A!");
        return grid[rowIdx]?.[best] ?? "";
      }
      for (let c = 0; c < header.length; c += 1) {
        if (lookupEquals(header[c] ?? "", lookup)) return grid[rowIdx]?.[c] ?? "";
      }
      throw new EvalError("#N/A!");
    }
    case "INDEX": {
      if (args.length < 2 || args.length > 3) throw new EvalError("#ERR!");
      const grid = expandRangeGrid(args[0], rows, visited);
      if (grid.length === 0 || (grid[0]?.length ?? 0) === 0) throw new EvalError("#REF!");
      if (args.length === 2) {
        const idx = Math.trunc(toNumber(evalNode(args[1], rows, visited)));
        if (grid.length === 1 && grid[0].length === 1) {
          if (idx !== 1) throw new EvalError("#REF!");
          return grid[0][0];
        }
        if (grid.length === 1) {
          if (idx < 1 || idx > grid[0].length) throw new EvalError("#REF!");
          return grid[0][idx - 1];
        }
        if ((grid[0]?.length ?? 0) === 1) {
          if (idx < 1 || idx > grid.length) throw new EvalError("#REF!");
          return grid[idx - 1][0];
        }
        throw new EvalError("#ERR!");
      }
      const rowNum = Math.trunc(toNumber(evalNode(args[1], rows, visited)));
      const colNum = Math.trunc(toNumber(evalNode(args[2], rows, visited)));
      if (rowNum < 1 || rowNum > grid.length || colNum < 1 || colNum > (grid[0]?.length ?? 0)) {
        throw new EvalError("#REF!");
      }
      return grid[rowNum - 1][colNum - 1];
    }
    case "MATCH": {
      if (args.length < 2 || args.length > 3) throw new EvalError("#ERR!");
      const lookup = evalNode(args[0], rows, visited);
      const grid = expandRangeGrid(args[1], rows, visited);
      const flat = flattenGrid(grid);
      const matchType = args.length === 3 ? Math.trunc(toNumber(evalNode(args[2], rows, visited))) : 0;
      if (matchType === 0) {
        for (let i = 0; i < flat.length; i += 1) {
          if (lookupEquals(flat[i], lookup)) return i + 1;
        }
        throw new EvalError("#N/A!");
      }
      if (matchType === 1) {
        let best = -1;
        for (let i = 0; i < flat.length; i += 1) {
          const cell = flat[i];
          if (lookupEquals(cell, lookup) || lookupLessThan(cell, lookup)) best = i;
          else if (lookupGreaterThan(cell, lookup)) break;
        }
        if (best === -1) throw new EvalError("#N/A!");
        return best + 1;
      }
      if (matchType === -1) {
        let best = -1;
        for (let i = 0; i < flat.length; i += 1) {
          const cell = flat[i];
          if (lookupEquals(cell, lookup) || lookupGreaterThan(cell, lookup)) best = i;
          else if (lookupLessThan(cell, lookup)) break;
        }
        if (best === -1) throw new EvalError("#N/A!");
        return best + 1;
      }
      throw new EvalError("#ERR!");
    }
    case "SUMIF": {
      if (args.length < 2 || args.length > 3) throw new EvalError("#ERR!");
      const criteriaGrid = expandRangeGrid(args[0], rows, visited);
      const sumGrid = args.length === 3 ? expandRangeGrid(args[2], rows, visited) : criteriaGrid;
      const criteria = getCriteriaValue(args[1], rows, visited);
      const cFlat = flattenGrid(criteriaGrid);
      const sFlat = flattenGrid(sumGrid);
      let sum = 0;
      for (let i = 0; i < cFlat.length; i += 1) {
        if (matchesCriteria(cFlat[i], criteria)) {
          const n = tryToNumber(sFlat[i] ?? "");
          if (n !== null) sum += n;
        }
      }
      return sum;
    }
    case "COUNTIF": {
      if (args.length !== 2) throw new EvalError("#ERR!");
      const criteriaGrid = expandRangeGrid(args[0], rows, visited);
      const criteria = getCriteriaValue(args[1], rows, visited);
      const cFlat = flattenGrid(criteriaGrid);
      let count = 0;
      for (const v of cFlat) if (matchesCriteria(v, criteria)) count += 1;
      return count;
    }
    case "AVERAGEIF": {
      if (args.length < 2 || args.length > 3) throw new EvalError("#ERR!");
      const criteriaGrid = expandRangeGrid(args[0], rows, visited);
      const avgGrid = args.length === 3 ? expandRangeGrid(args[2], rows, visited) : criteriaGrid;
      const criteria = getCriteriaValue(args[1], rows, visited);
      const cFlat = flattenGrid(criteriaGrid);
      const aFlat = flattenGrid(avgGrid);
      let sum = 0;
      let count = 0;
      for (let i = 0; i < cFlat.length; i += 1) {
        if (matchesCriteria(cFlat[i], criteria)) {
          const n = tryToNumber(aFlat[i] ?? "");
          if (n !== null) {
            sum += n;
            count += 1;
          }
        }
      }
      if (count === 0) throw new EvalError("#DIV/0!");
      return sum / count;
    }
    case "MEDIAN": {
      const vals: number[] = [];
      for (const a of args) vals.push(...expandNumeric(a, rows, visited));
      if (vals.length === 0) throw new EvalError("#DIV/0!");
      const sorted = [...vals].sort((a, b) => a - b);
      const mid = Math.floor(sorted.length / 2);
      if (sorted.length % 2 === 1) return sorted[mid];
      return (sorted[mid - 1] + sorted[mid]) / 2;
    }
    case "STDEV": {
      const vals: number[] = [];
      for (const a of args) vals.push(...expandNumeric(a, rows, visited));
      if (vals.length < 2) throw new EvalError("#DIV/0!");
      const mean = vals.reduce((a, b) => a + b, 0) / vals.length;
      const variance = vals.reduce((acc, v) => acc + (v - mean) * (v - mean), 0) / (vals.length - 1);
      return Math.sqrt(variance);
    }
    case "ABS": {
      if (args.length !== 1) throw new EvalError("#ERR!");
      return Math.abs(toNumber(evalNode(args[0], rows, visited)));
    }
    case "SQRT": {
      if (args.length !== 1) throw new EvalError("#ERR!");
      const n = toNumber(evalNode(args[0], rows, visited));
      if (n < 0) throw new EvalError("#NUM!");
      return Math.sqrt(n);
    }
    case "POWER": {
      if (args.length !== 2) throw new EvalError("#ERR!");
      const base = toNumber(evalNode(args[0], rows, visited));
      const exp = toNumber(evalNode(args[1], rows, visited));
      const result = Math.pow(base, exp);
      if (Number.isNaN(result)) throw new EvalError("#NUM!");
      if (!Number.isFinite(result)) throw new EvalError("#DIV/0!");
      return result;
    }
    case "CONCAT":
    case "CONCATENATE": {
      let out = "";
      for (const a of args) {
        if (a.kind === "range") {
          const g = expandRangeGrid(a, rows, visited);
          for (const cell of flattenGrid(g)) out += valueToText(cell);
        } else {
          out += valueToText(evalNode(a, rows, visited));
        }
      }
      return out;
    }
    case "LEFT": {
      if (args.length < 1 || args.length > 2) throw new EvalError("#ERR!");
      const text = valueToText(evalNode(args[0], rows, visited));
      const n = args.length === 2 ? Math.trunc(toNumber(evalNode(args[1], rows, visited))) : 1;
      if (n < 0) throw new EvalError("#ERR!");
      return text.slice(0, n);
    }
    case "RIGHT": {
      if (args.length < 1 || args.length > 2) throw new EvalError("#ERR!");
      const text = valueToText(evalNode(args[0], rows, visited));
      const n = args.length === 2 ? Math.trunc(toNumber(evalNode(args[1], rows, visited))) : 1;
      if (n < 0) throw new EvalError("#ERR!");
      if (n === 0) return "";
      return text.slice(-n);
    }
    case "LEN": {
      if (args.length !== 1) throw new EvalError("#ERR!");
      if (args[0].kind === "range") throw new EvalError("#ERR!");
      return valueToText(evalNode(args[0], rows, visited)).length;
    }
    case "UPPER": {
      if (args.length !== 1) throw new EvalError("#ERR!");
      return valueToText(evalNode(args[0], rows, visited)).toUpperCase();
    }
    case "LOWER": {
      if (args.length !== 1) throw new EvalError("#ERR!");
      return valueToText(evalNode(args[0], rows, visited)).toLowerCase();
    }
    case "TRIM": {
      if (args.length !== 1) throw new EvalError("#ERR!");
      return valueToText(evalNode(args[0], rows, visited)).replace(/\s+/g, " ").trim();
    }
    case "TODAY": {
      if (args.length !== 0) throw new EvalError("#ERR!");
      const now = new Date();
      const yyyy = now.getFullYear();
      const mm = String(now.getMonth() + 1).padStart(2, "0");
      const dd = String(now.getDate()).padStart(2, "0");
      return `${yyyy}-${mm}-${dd}`;
    }
    default:
      throw new EvalError("#ERR!");
  }
}

function formatNumber(n: number): string {
  if (!Number.isFinite(n)) {
    throw new EvalError("#DIV/0!");
  }
  const rounded = Math.round(n * 1e10) / 1e10;
  if (Object.is(rounded, -0)) return "0";
  if (Number.isInteger(rounded)) return String(rounded);
  return String(parseFloat(rounded.toFixed(10)));
}

function formatValue(v: Value): string {
  if (typeof v === "boolean") return v ? "TRUE" : "FALSE";
  if (typeof v === "number") return formatNumber(v);
  if (v === "") return "";
  if (isErrorCode(v)) return v;
  // Numeric strings from cell refs stay as-is unless they are numbers handled above?
  // If cell holds "8.2", eval returns string "8.2" -> emit as-is.
  return v;
}

/**
 * Evaluate a raw cell value against the grid.
 * Non-formula values are returned unchanged.
 */
export function evaluateCell(raw: string, rows: string[][]): string {
  if (!raw.startsWith("=")) {
    return raw;
  }
  try {
    const tokens = tokenize(raw.slice(1));
    if (tokens.length <= 1) {
      return "#ERR!";
    }
    const ast = new Parser(tokens).parse();
    const result = evalNode(ast, rows, new Set());
    return formatValue(result);
  } catch (e) {
    if (e instanceof EvalError) return e.code;
    return "#ERR!";
  }
}

/**
 * Evaluate every cell of an immutable rows snapshot in one batched pass.
 * Returns computed display strings sized `rows.length x colCount` (defaults
 * to the widest row). Each cell is evaluated at most once per call thanks to
 * the snapshot-bounded memo in evalCellValue; ranges and chains therefore
 * reuse dependency results instead of re-tokenizing them per reference.
 * Blank and out-of-row trailing cells compute to "", mirroring the grid
 * view; out-of-range references inside formulas keep their #REF! semantics.
 */
export function evaluateGrid(rows: string[][], colCount?: number): string[][] {
  const width =
    colCount ?? rows.reduce((max, row) => Math.max(max, row.length), 0);
  const visited = makeBatchVisited();
  const batch = visited.batch as BatchContext;
  const computed = rows.map((row, r) =>
    Array.from({ length: width }, (_, c) => {
      if (c >= row.length) return "";
      try {
        const value = evalCellValue(c, r, rows, visited);
        return formatValue(value);
      } catch (e) {
        if (e instanceof EvalError) return e.code;
        return "#ERR!";
      }
    }),
  );
  if (!batch.sawCycle) return computed;
  // Any cycle means per-cell results can vary with traversal, so the batched
  // values may differ from reference top-level semantics. Discard them and
  // recompute each cell with the old per-cell path. Acyclic grids never bail.
  return rows.map((row) =>
    Array.from({ length: width }, (_, c) => evaluateCell(row[c] ?? "", rows)),
  );
}
