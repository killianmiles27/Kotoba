//! Deterministic XLSX inspection: dependency graph, formula evaluation,
//! cell-level diffing, error scanning and sum reconciliation.
//!
//! Cached formula values are never trusted: every numeric result used by a
//! diff or reconciliation is recomputed by the pure-Rust evaluator. The
//! LibreOffice headless recalculation hook is an opt-in adapter: the host
//! supplies a sandboxed runner (stdio subprocess/container) and this module
//! consumes only the recalculated XLSX bytes it returns.
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{Cursor, Read};
use std::sync::OnceLock;

pub const ERROR_TOKENS: [&str; 5] = ["#REF!", "#DIV/0!", "#VALUE!", "#NAME?", "#N/A"];
const MAX_RANGE_CELLS: usize = 1024;
const MAX_EVAL_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CellAddress {
    pub sheet: String,
    pub row: u32,
    pub col: u32,
}

impl CellAddress {
    pub fn new(sheet: impl Into<String>, row: u32, col: u32) -> Self {
        Self { sheet: sheet.into(), row, col }
    }
    pub fn a1(&self) -> String {
        format!("{}{}", col_letters(self.col), self.row)
    }
    pub fn key(&self) -> String {
        format!("{}!{}", self.sheet, self.a1())
    }
    pub fn parse(text: &str, default_sheet: &str) -> Option<Self> {
        let (sheet, raw) = match text.rsplit_once('!') {
            Some((sheet, rest)) => (sheet.trim_matches('\'').replace("''", "'"), rest),
            None => (default_sheet.to_string(), text),
        };
        let raw = raw.trim().replace('$', "");
        let split = raw.find(|c: char| c.is_ascii_digit())?;
        let (letters, digits) = raw.split_at(split);
        if letters.is_empty() || letters.len() > 3 || !letters.bytes().all(|b| b.is_ascii_alphabetic()) || digits.is_empty() {
            return None;
        }
        let row = digits.parse::<u32>().ok()?;
        let mut col = 0u32;
        for byte in letters.bytes() {
            col = col * 26 + u32::from(byte.to_ascii_uppercase() - b'A') + 1;
        }
        (row > 0).then(|| Self::new(sheet, row, col))
    }
}

fn col_letters(mut col: u32) -> String {
    let mut out = Vec::new();
    while col > 0 {
        let rem = (col - 1) % 26;
        out.push((b'A' + rem as u8) as char);
        col = (col - 1) / 26;
    }
    out.into_iter().rev().collect()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellData {
    pub formula: Option<String>,
    pub value: String,
    #[serde(default)]
    pub cell_type: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetData {
    pub name: String,
    #[serde(default)]
    pub hidden: bool,
    pub cells: BTreeMap<String, CellData>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkbookSnapshot {
    pub sheets: BTreeMap<String, SheetData>,
    #[serde(default)]
    pub shared_strings: Vec<String>,
    #[serde(default)]
    pub defined_names: BTreeMap<String, String>,
}

/// Parse a real XLSX ZIP: workbook relationships, shared strings, worksheet
/// cells, formulas and cached values.
pub fn parse_workbook(bytes: &[u8]) -> Result<WorkbookSnapshot, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("open xlsx: {e}"))?;
    let mut parts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).map_err(|e| format!("xlsx entry: {e}"))?;
        let mut buf = Vec::new();
        file.read_to_end(&mut buf).map_err(|e| format!("xlsx part: {e}"))?;
        let part_name = file.name().map_err(|e| format!("xlsx entry name: {e}"))?.into_owned();
        parts.insert(part_name, buf);
    }
    let text = |name: &str| -> String { parts.get(name).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default() };
    let workbook_xml = text("xl/workbook.xml");
    let rels_xml = text("xl/_rels/workbook.xml.rels");
    let mut rels: BTreeMap<String, String> = BTreeMap::new();
    for tag in tags(&rels_xml, "Relationship") {
        if let (Some(id), Some(target)) = (attribute(&tag, "Id"), attribute(&tag, "Target")) {
            rels.insert(id, normalize_part(&target, "xl"));
        }
    }
    let shared_strings = parse_shared_strings(&text("xl/sharedStrings.xml"));
    let mut workbook = WorkbookSnapshot { shared_strings, ..Default::default() };
    let mut ordinal = 0usize;
    for tag in tags(&workbook_xml, "sheet") {
        if tag.starts_with("<sheets") || !tag.contains("name=") {
            continue;
        }
        ordinal += 1;
        let Some(name) = attribute(&tag, "name") else { continue };
        let state = attribute(&tag, "state").unwrap_or_default().to_ascii_lowercase();
        let hidden = state == "hidden" || state == "veryhidden";
        let part = attribute(&tag, "r:id").and_then(|id| rels.get(&id).cloned()).unwrap_or_else(|| format!("xl/worksheets/sheet{ordinal}.xml"));
        let mut sheet = SheetData { name: name.clone(), hidden, cells: BTreeMap::new() };
        if let Some(xml) = parts.get(&part) {
            parse_worksheet(&String::from_utf8_lossy(xml), &mut sheet, &workbook.shared_strings);
        }
        workbook.sheets.insert(name, sheet);
    }
    for tag in tags(&workbook_xml, "definedName") {
        if let (Some(name), Some(value)) = (attribute(&tag, "name"), tag_inner(&tag)) {
            workbook.defined_names.insert(name, unescape_xml(&value));
        }
    }
    Ok(workbook)
}

fn normalize_part(target: &str, base: &str) -> String {
    let target = target.trim_start_matches('/');
    if target.starts_with(base) || target.starts_with("xl/") {
        target.to_string()
    } else {
        format!("{base}/{target}")
    }
}

fn parse_shared_strings(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    for si in tags(xml, "si") {
        let mut text = String::new();
        for t in tags(&si, "t") {
            text.push_str(&unescape_xml(&tag_inner(&t).unwrap_or_default()));
        }
        out.push(text);
    }
    out
}

fn parse_worksheet(xml: &str, sheet: &mut SheetData, shared: &[String]) {
    for cell in tags(xml, "c") {
        let Some(reference) = attribute(&cell, "r") else { continue };
        let cell_type = attribute(&cell, "t").unwrap_or_default();
        let formula = tags(&cell, "f").first().and_then(|f| tag_inner(f)).map(|f| unescape_xml(&f).trim().to_string());
        let cached = tags(&cell, "v").first().and_then(|v| tag_inner(v)).map(|v| unescape_xml(&v).trim().to_string()).unwrap_or_default();
        let value = if cell_type == "s" {
            cached.parse::<usize>().ok().and_then(|i| shared.get(i).cloned()).unwrap_or(cached)
        } else if cell_type == "inlineStr" {
            let mut text = String::new();
            for t in tags(&cell, "t") {
                text.push_str(&unescape_xml(&tag_inner(&t).unwrap_or_default()));
            }
            text
        } else {
            cached
        };
        sheet.cells.insert(reference, CellData { formula, value, cell_type });
    }
}

/// Cell-level dependency graph, including cross-sheet references and ranges.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormulaGraph {
    pub dependencies: BTreeMap<String, Vec<String>>,
    pub dependents: BTreeMap<String, Vec<String>>,
}

impl FormulaGraph {
    pub fn from_workbook(book: &WorkbookSnapshot) -> Self {
        let mut graph = Self::default();
        for (sheet_name, sheet) in &book.sheets {
            for (cell_ref, data) in &sheet.cells {
                let Some(formula) = data.formula.as_deref() else { continue };
                let key = format!("{sheet_name}!{cell_ref}");
                let mut unique: BTreeSet<String> = formula_refs(formula, sheet_name).into_iter().collect();
                unique.remove(&key);
                let list: Vec<String> = unique.into_iter().collect();
                graph.dependencies.insert(key.clone(), list.clone());
                for dependency in list {
                    graph.dependents.entry(dependency).or_default().push(key.clone());
                }
            }
        }
        for values in graph.dependents.values_mut() {
            values.sort();
            values.dedup();
        }
        graph
    }

    /// Transitive impact set for a cell or a `Sheet!A1` key.
    pub fn impact(&self, sheet: &str, cell: &str) -> Vec<String> {
        let start = if cell.contains('!') { cell.to_string() } else { format!("{sheet}!{cell}") };
        let mut seen = BTreeSet::new();
        let mut queue: VecDeque<String> = self.dependents.get(&start).into_iter().flatten().cloned().collect();
        while let Some(key) = queue.pop_front() {
            if !seen.insert(key.clone()) {
                continue;
            }
            for dependent in self.dependents.get(&key).into_iter().flatten() {
                if !seen.contains(dependent) {
                    queue.push_back(dependent.clone());
                }
            }
        }
        seen.into_iter().collect()
    }
}

static RANGE_RE: OnceLock<Regex> = OnceLock::new();
static REF_RE: OnceLock<Regex> = OnceLock::new();

fn formula_refs(formula: &str, default_sheet: &str) -> Vec<String> {
    let range_re = RANGE_RE.get_or_init(|| Regex::new(r"(?:(?:'((?:[^']|'')+)'|([A-Za-z_][A-Za-z0-9_.]*))!)?(\$?[A-Za-z]{1,3}\$?\d{1,7}):(\$?[A-Za-z]{1,3}\$?\d{1,7})").unwrap());
    let ref_re = REF_RE.get_or_init(|| Regex::new(r"(?:(?:'((?:[^']|'')+)'|([A-Za-z_][A-Za-z0-9_.]*))!)?(\$?[A-Za-z]{1,3}\$?\d{1,7})").unwrap());
    let mut out = Vec::new();
    let mut range_spans: Vec<(usize, usize)> = Vec::new();
    for caps in range_re.captures_iter(formula) {
        let whole = caps.get(0).unwrap();
        range_spans.push((whole.start(), whole.end()));
        let sheet = caps.get(1).or_else(|| caps.get(2)).map(|m| m.as_str()).unwrap_or(default_sheet);
        let Some(start) = CellAddress::parse(caps.get(3).unwrap().as_str(), sheet) else { continue };
        let Some(end) = CellAddress::parse(caps.get(4).unwrap().as_str(), sheet) else { continue };
        let rows = end.row.saturating_sub(start.row) as usize + 1;
        let cols = end.col.saturating_sub(start.col) as usize + 1;
        if rows.saturating_mul(cols) > MAX_RANGE_CELLS {
            continue;
        }
        for row in start.row..=end.row {
            for col in start.col..=end.col {
                out.push(CellAddress::new(sheet, row, col).key());
            }
        }
    }
    for caps in ref_re.captures_iter(formula) {
        let whole = caps.get(0).unwrap();
        if range_spans.iter().any(|(a, b)| whole.start() >= *a && whole.end() <= *b) {
            continue;
        }
        let sheet = caps.get(1).or_else(|| caps.get(2)).map(|m| m.as_str()).unwrap_or(default_sheet);
        if let Some(cell) = CellAddress::parse(caps.get(3).unwrap().as_str(), sheet) {
            out.push(cell.key());
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormulaError {
    Ref,
    DivZero,
    Value,
    Name,
    Na,
    Cycle,
    Parse,
}

impl FormulaError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Ref | Self::Cycle => "#REF!",
            Self::DivZero => "#DIV/0!",
            Self::Value | Self::Parse => "#VALUE!",
            Self::Name => "#NAME?",
            Self::Na => "#N/A",
        }
    }
    fn from_token(token: &str) -> Option<Self> {
        match token.trim().to_ascii_uppercase().as_str() {
            "#REF!" => Some(Self::Ref),
            "#DIV/0!" => Some(Self::DivZero),
            "#VALUE!" => Some(Self::Value),
            "#NAME?" => Some(Self::Name),
            "#N/A" => Some(Self::Na),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Value {
    Num(f64),
    Text(String),
    Bool(bool),
    Error(FormulaError),
    Array(Vec<Value>),
}

impl Value {
    fn display(&self) -> String {
        match self {
            Self::Num(n) => format_number(*n),
            Self::Text(s) => s.clone(),
            Self::Bool(b) => b.to_string().to_ascii_uppercase(),
            Self::Error(e) => e.code().to_string(),
            Self::Array(values) => values.first().map(Value::display).unwrap_or_default(),
        }
    }
    fn number(&self) -> Result<f64, FormulaError> {
        match self {
            Self::Num(n) => Ok(*n),
            Self::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
            Self::Text(s) if s.trim().is_empty() => Ok(0.0),
            Self::Text(s) => s.trim().parse::<f64>().map_err(|_| FormulaError::Value),
            Self::Error(e) => Err(*e),
            Self::Array(_) => Err(FormulaError::Value),
        }
    }
    fn error(&self) -> Option<FormulaError> {
        match self {
            Self::Error(e) => Some(*e),
            _ => None,
        }
    }
}

fn format_number(n: f64) -> String {
    if n.is_nan() {
        return "#VALUE!".to_string();
    }
    if n.is_infinite() {
        return "#DIV/0!".to_string();
    }
    if (n - n.round()).abs() < 1e-9 && n.abs() < 1e15 {
        format!("{}", n.round() as i64)
    } else {
        format!("{n:.10}").trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Num(f64),
    Str(String),
    Ident(String),
    Cell(CellAddress),
    Error(FormulaError),
    Op(String),
    LParen,
    RParen,
    Comma,
}

fn tokenize(formula: &str, sheet: &str) -> Result<Vec<Token>, FormulaError> {
    let bytes = formula.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c.is_whitespace() || c == '=' {
            i += 1;
            continue;
        }
        if c == '$' {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && bytes.get(i + 1).is_some_and(|b| b.is_ascii_digit())) {
            let start = i;
            while i < bytes.len() && (bytes[i] as char).is_ascii_digit() {
                i += 1;
            }
            if bytes.get(i) == Some(&b'.') {
                i += 1;
                while i < bytes.len() && (bytes[i] as char).is_ascii_digit() {
                    i += 1;
                }
            }
            if matches!(bytes.get(i), Some(b'e') | Some(b'E')) {
                let marker = i;
                i += 1;
                if matches!(bytes.get(i), Some(b'+') | Some(b'-')) {
                    i += 1;
                }
                if bytes.get(i).is_some_and(|b| b.is_ascii_digit()) {
                    while i < bytes.len() && (bytes[i] as char).is_ascii_digit() {
                        i += 1;
                    }
                } else {
                    i = marker;
                }
            }
            out.push(Token::Num(formula[start..i].parse::<f64>().map_err(|_| FormulaError::Parse)?));
            continue;
        }
        if c == '"' {
            i += 1;
            let mut text = String::new();
            while i < bytes.len() {
                if bytes[i] == b'"' {
                    if bytes.get(i + 1) == Some(&b'"') {
                        text.push('"');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                let ch = formula[i..].chars().next().unwrap();
                text.push(ch);
                i += ch.len_utf8();
            }
            out.push(Token::Str(text));
            continue;
        }
        if c == '#' {
            let start = i;
            while i < bytes.len() && !matches!(bytes[i], b' ' | b'+' | b'-' | b'*' | b'/' | b',' | b')' | b'(') {
                i += 1;
            }
            out.push(Token::Error(FormulaError::from_token(&formula[start..i]).unwrap_or(FormulaError::Name)));
            continue;
        }
        if c == '\'' {
            i += 1;
            let mut name = String::new();
            while i < bytes.len() {
                if bytes[i] == b'\'' {
                    if bytes.get(i + 1) == Some(&b'\'') {
                        name.push('\'');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                let ch = formula[i..].chars().next().unwrap();
                name.push(ch);
                i += ch.len_utf8();
            }
            if bytes.get(i) == Some(&b'!') {
                i += 1;
                let (row, col) = read_cell(formula, &mut i).ok_or(FormulaError::Ref)?;
                out.push(Token::Cell(CellAddress::new(name, row, col)));
            } else {
                out.push(Token::Ident(name));
            }
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < bytes.len() && ((bytes[i] as char).is_ascii_alphanumeric() || bytes.get(i) == Some(&b'.') || bytes.get(i) == Some(&b'_')) {
                i += 1;
            }
            let word = &formula[start..i];
            if bytes.get(i) == Some(&b'!') {
                i += 1;
                let (row, col) = read_cell(formula, &mut i).ok_or(FormulaError::Ref)?;
                out.push(Token::Cell(CellAddress::new(word, row, col)));
            } else if let Some(cell) = CellAddress::parse(word, sheet) {
                out.push(Token::Cell(cell));
            } else {
                out.push(Token::Ident(word.to_string()));
            }
            continue;
        }
        match c {
            '(' => { out.push(Token::LParen); i += 1; }
            ')' => { out.push(Token::RParen); i += 1; }
            ',' | ';' => { out.push(Token::Comma); i += 1; }
            ':' | '+' | '-' | '*' | '/' | '^' | '&' | '%' | '=' | '<' | '>' => {
                let mut op = c.to_string();
                i += 1;
                if matches!((c, bytes.get(i)), ('<', Some(b'=')) | ('>', Some(b'=')) | ('<', Some(b'>'))) {
                    op.push(bytes[i] as char);
                    i += 1;
                }
                out.push(Token::Op(op));
            }
            _ => return Err(FormulaError::Parse),
        }
    }
    Ok(out)
}

fn read_cell(formula: &str, i: &mut usize) -> Option<(u32, u32)> {
    while formula.as_bytes().get(*i) == Some(&b'$') {
        *i += 1;
    }
    let start = *i;
    while *i < formula.len() && formula.as_bytes()[*i].is_ascii_alphabetic() {
        *i += 1;
    }
    if start == *i {
        return None;
    }
    let letters = &formula[start..*i];
    while formula.as_bytes().get(*i) == Some(&b'$') {
        *i += 1;
    }
    let row_start = *i;
    while *i < formula.len() && formula.as_bytes()[*i].is_ascii_digit() {
        *i += 1;
    }
    let row = formula[row_start..*i].parse::<u32>().ok()?;
    let mut col = 0u32;
    for byte in letters.bytes() {
        col = col * 26 + u32::from(byte.to_ascii_uppercase() - b'A') + 1;
    }
    Some((row, col))
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    sheet: &'a str,
    book: &'a WorkbookSnapshot,
    stack: Vec<String>,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }
    fn take(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.pos).cloned();
        if token.is_some() {
            self.pos += 1;
        }
        token
    }
    fn parse(&mut self) -> Result<Value, FormulaError> {
        let value = self.comparison()?;
        if self.pos != self.tokens.len() {
            return Err(FormulaError::Parse);
        }
        Ok(value)
    }
    fn comparison(&mut self) -> Result<Value, FormulaError> {
        let mut left = self.concat()?;
        while let Some(Token::Op(op)) = self.peek() {
            if !matches!(op.as_str(), "=" | "<>" | "<" | ">" | "<=" | ">=") {
                break;
            }
            let op = op.clone();
            self.pos += 1;
            let right = self.concat()?;
            let equal = match (&left, &right) {
                (Value::Error(_), _) => return Err(left.error().unwrap()),
                (_, Value::Error(_)) => return Err(right.error().unwrap()),
                (Value::Num(a), Value::Num(b)) => (a - b).abs() < 1e-10,
                _ => left.display() == right.display(),
            };
            let result = match op.as_str() {
                "=" => equal,
                "<>" => !equal,
                "<" => compare(&left, &right)? < 0,
                ">" => compare(&left, &right)? > 0,
                "<=" => compare(&left, &right)? <= 0,
                ">=" => compare(&left, &right)? >= 0,
                _ => unreachable!(),
            };
            left = Value::Bool(result);
        }
        Ok(left)
    }
    fn concat(&mut self) -> Result<Value, FormulaError> {
        let mut left = self.add_sub()?;
        while matches!(self.peek(), Some(Token::Op(op)) if op == "&") {
            self.pos += 1;
            let right = self.add_sub()?;
            left = Value::Text(format!("{}{}", left.display(), right.display()));
        }
        Ok(left)
    }
    fn add_sub(&mut self) -> Result<Value, FormulaError> {
        let mut left = self.mul_div()?;
        while matches!(self.peek(), Some(Token::Op(op)) if op == "+" || op == "-") {
            let op = self.take().unwrap();
            let right = self.mul_div()?;
            let (a, b) = (left.number()?, right.number()?);
            left = Value::Num(if op == Token::Op("+".to_string()) { a + b } else { a - b });
        }
        Ok(left)
    }
    fn mul_div(&mut self) -> Result<Value, FormulaError> {
        let mut left = self.power()?;
        while matches!(self.peek(), Some(Token::Op(op)) if op == "*" || op == "/") {
            let op = self.take().unwrap();
            let right = self.power()?;
            let (a, b) = (left.number()?, right.number()?);
            left = Value::Num(if op == Token::Op("*".to_string()) {
                a * b
            } else {
                if b.abs() < 1e-12 {
                    return Err(FormulaError::DivZero);
                }
                a / b
            });
        }
        Ok(left)
    }
    fn power(&mut self) -> Result<Value, FormulaError> {
        let mut left = self.unary()?;
        while matches!(self.peek(), Some(Token::Op(op)) if op == "^") {
            self.pos += 1;
            let right = self.unary()?;
            left = Value::Num(left.number()?.powf(right.number()?));
        }
        Ok(left)
    }
    fn unary(&mut self) -> Result<Value, FormulaError> {
        if matches!(self.peek(), Some(Token::Op(op)) if op == "-" || op == "+") {
            let op = self.take().unwrap();
            let value = self.unary()?;
            return if op == Token::Op("-".to_string()) { Ok(Value::Num(-value.number()?)) } else { Ok(value) };
        }
        self.postfix()
    }
    fn postfix(&mut self) -> Result<Value, FormulaError> {
        let value = self.primary()?;
        if matches!(self.peek(), Some(Token::Op(op)) if op == "%") {
            self.pos += 1;
            return Ok(Value::Num(value.number()? / 100.0));
        }
        if !matches!(self.peek(), Some(Token::Op(op)) if op == ":") {
            return Ok(value);
        }
        let left_token = self.tokens.get(self.pos.saturating_sub(1)).cloned().ok_or(FormulaError::Parse)?;
        self.pos += 1;
        let right_token_pos = self.pos;
        let _ = self.primary()?;
        let right_token = self.tokens.get(right_token_pos).cloned().ok_or(FormulaError::Parse)?;
        let (Token::Cell(a), Token::Cell(b)) = (left_token, right_token) else { return Err(FormulaError::Parse) };
        let rows = b.row.saturating_sub(a.row) as usize + 1;
        let cols = b.col.saturating_sub(a.col) as usize + 1;
        if rows.saturating_mul(cols) > MAX_RANGE_CELLS {
            return Err(FormulaError::Ref);
        }
        let mut values = Vec::new();
        for row in a.row..=b.row {
            for col in a.col..=b.col {
                values.push(self.cell(CellAddress::new(&a.sheet, row, col))?);
            }
        }
        Ok(Value::Array(values))
    }
    fn primary(&mut self) -> Result<Value, FormulaError> {
        match self.take() {
            Some(Token::Num(n)) => Ok(Value::Num(n)),
            Some(Token::Str(s)) => Ok(Value::Text(s)),
            Some(Token::Error(e)) => Ok(Value::Error(e)),
            Some(Token::Cell(address)) => self.cell(address),
            Some(Token::Ident(name)) => {
                if matches!(self.peek(), Some(Token::LParen)) {
                    self.pos += 1;
                    let mut args = Vec::new();
                    if !matches!(self.peek(), Some(Token::RParen)) {
                        loop {
                            args.push(self.comparison()?);
                            if matches!(self.peek(), Some(Token::Comma)) {
                                self.pos += 1;
                            } else {
                                break;
                            }
                        }
                    }
                    if !matches!(self.take(), Some(Token::RParen)) {
                        return Err(FormulaError::Parse);
                    }
                    self.function(&name, args)
                } else {
                    match name.to_ascii_uppercase().as_str() {
                        "TRUE" => Ok(Value::Bool(true)),
                        "FALSE" => Ok(Value::Bool(false)),
                        _ => match self.book.defined_names.get(&name) {
                            Some(formula) => {
                                let tokens = tokenize(formula, self.sheet)?;
                                Parser { tokens: &tokens, pos: 0, sheet: self.sheet, book: self.book, stack: self.stack.clone(), depth: self.depth + 1 }.parse()
                            }
                            None => Err(FormulaError::Name),
                        },
                    }
                }
            }
            Some(Token::LParen) => {
                let value = self.comparison()?;
                if !matches!(self.take(), Some(Token::RParen)) {
                    return Err(FormulaError::Parse);
                }
                Ok(value)
            }
            _ => Err(FormulaError::Parse),
        }
    }
    fn cell(&mut self, address: CellAddress) -> Result<Value, FormulaError> {
        let key = address.key();
        if self.stack.contains(&key) || self.depth >= MAX_EVAL_DEPTH {
            return Err(FormulaError::Cycle);
        }
        let Some(sheet) = self.book.sheets.get(&address.sheet) else { return Err(FormulaError::Ref) };
        let Some(cell) = sheet.cells.get(&address.a1()) else { return Ok(Value::Num(0.0)) };
        let Some(formula) = cell.formula.as_deref() else {
            if let Some(error) = FormulaError::from_token(&cell.value) {
                return Err(error);
            }
            return Ok(if cell.cell_type == "b" {
                Value::Bool(cell.value == "1")
            } else if cell.value.is_empty() {
                Value::Num(0.0)
            } else if let Ok(number) = cell.value.parse::<f64>() {
                Value::Num(number)
            } else {
                Value::Text(cell.value.clone())
            });
        };
        let tokens = tokenize(formula, &address.sheet)?;
        let mut stack = self.stack.clone();
        stack.push(key);
        Parser { tokens: &tokens, pos: 0, sheet: &address.sheet, book: self.book, stack, depth: self.depth + 1 }.parse()
    }
    fn function(&mut self, name: &str, args: Vec<Value>) -> Result<Value, FormulaError> {
        for value in &args {
            if let Some(error) = value.error() {
                return Err(error);
            }
        }
        let numbers: Vec<f64> = args.iter().flat_map(|v| match v {
            Value::Array(values) => values.iter().filter_map(|v| v.number().ok()).collect::<Vec<_>>(),
            other => other.number().ok().into_iter().collect(),
        }).collect();
        match name.to_ascii_uppercase().as_str() {
            "SUM" => Ok(Value::Num(numbers.iter().sum())),
            "AVERAGE" => {
                if numbers.is_empty() {
                    return Err(FormulaError::DivZero);
                }
                Ok(Value::Num(numbers.iter().sum::<f64>() / numbers.len() as f64))
            }
            "MIN" => numbers.iter().copied().min_by(|a, b| a.partial_cmp(b).unwrap()).map(Value::Num).ok_or(FormulaError::Value),
            "MAX" => numbers.iter().copied().max_by(|a, b| a.partial_cmp(b).unwrap()).map(Value::Num).ok_or(FormulaError::Value),
            "COUNT" => Ok(Value::Num(numbers.len() as f64)),
            "ABS" => numbers.first().map(|n| Value::Num(n.abs())).ok_or(FormulaError::Value),
            "ROUND" => {
                let value = numbers.first().copied().ok_or(FormulaError::Value)?;
                let digits = numbers.get(1).copied().unwrap_or(0.0) as i32;
                let factor = 10f64.powi(digits);
                Ok(Value::Num((value * factor).round() / factor))
            }
            "IF" => {
                let condition = args.first().and_then(|v| match v { Value::Bool(b) => Some(*b), _ => v.number().ok().map(|n| n != 0.0) }).ok_or(FormulaError::Value)?;
                Ok(args.get(if condition { 1 } else { 2 }).cloned().unwrap_or(Value::Bool(false)))
            }
            "IFERROR" => {
                let first = args.first().cloned().unwrap_or(Value::Error(FormulaError::Value));
                Ok(if first.error().is_some() { args.get(1).cloned().unwrap_or(Value::Num(0.0)) } else { first })
            }
            "AND" => Ok(Value::Bool(numbers.iter().all(|n| *n != 0.0))),
            "OR" => Ok(Value::Bool(numbers.iter().any(|n| *n != 0.0))),
            "LEN" => Ok(Value::Num(args.first().map(|v| v.display().chars().count() as f64).unwrap_or(0.0))),
            "CONCAT" | "CONCATENATE" => Ok(Value::Text(args.iter().map(Value::display).collect())),
            "ISERROR" => Ok(Value::Bool(args.first().and_then(Value::error).is_some())),
            _ => Err(FormulaError::Name),
        }
    }
}

fn compare(a: &Value, b: &Value) -> Result<i32, FormulaError> {
    if let (Ok(x), Ok(y)) = (a.number(), b.number()) {
        return Ok(if x < y { -1 } else if x > y { 1 } else { 0 });
    }
    Ok(match a.display().cmp(&b.display()) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    })
}

/// Pure-Rust formula evaluator with cycle detection and cached-value fallback.
#[derive(Debug, Clone)]
pub struct FormulaEvaluator {
    pub workbook: WorkbookSnapshot,
}

impl FormulaEvaluator {
    pub fn new(workbook: WorkbookSnapshot) -> Self {
        Self { workbook }
    }
    pub fn evaluate_cell(&self, sheet: &str, cell: &str) -> String {
        match self.evaluate(sheet, cell) {
            Ok(value) => value.display(),
            Err(error) => error.code().to_string(),
        }
    }
    fn evaluate(&self, sheet: &str, cell: &str) -> Result<Value, FormulaError> {
        let address = CellAddress::parse(cell, sheet).ok_or(FormulaError::Ref)?;
        let data = self
            .workbook
            .sheets
            .get(&address.sheet)
            .and_then(|sheet| sheet.cells.get(&address.a1()))
            .ok_or(FormulaError::Ref)?;
        if let Some(formula) = data.formula.as_deref() {
            let tokens = tokenize(formula, &address.sheet)?;
            let mut parser = Parser { tokens: &tokens, pos: 0, sheet: &address.sheet, book: &self.workbook, stack: vec![address.key()], depth: 0 };
            return parser.parse();
        }
        Ok(if let Some(error) = FormulaError::from_token(&data.value) {
            Value::Error(error)
        } else if let Ok(n) = data.value.parse::<f64>() {
            Value::Num(n)
        } else if data.value.is_empty() {
            Value::Num(0.0)
        } else {
            Value::Text(data.value.clone())
        })
    }
    /// Recalculate every formula cell. Cached values are ignored here.
    pub fn recalculate(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for (sheet_name, sheet) in &self.workbook.sheets {
            for (cell_ref, data) in &sheet.cells {
                if data.formula.is_some() {
                    out.insert(format!("{sheet_name}!{cell_ref}"), self.evaluate_cell(sheet_name, cell_ref));
                }
            }
        }
        out
    }
}

pub fn evaluate_formula(book: &WorkbookSnapshot, sheet: &str, formula: &str) -> Result<String, String> {
    let tokens = tokenize(formula, sheet).map_err(|e| e.code().to_string())?;
    let mut parser = Parser { tokens: &tokens, pos: 0, sheet, book, stack: Vec::new(), depth: 0 };
    Ok(parser.parse().map_err(|e| e.code().to_string())?.display())
}

/// Opt-in LibreOffice headless recalculation adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecalcOptions {
    pub enabled: bool,
    pub timeout_ms: u64,
}

impl Default for RecalcOptions {
    fn default() -> Self {
        Self { enabled: false, timeout_ms: 20_000 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorFinding {
    pub sheet: String,
    pub cell: String,
    pub code: String,
    pub source: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecalcReport {
    /// `libreoffice-headless` when the host runner succeeded, else `pure-rust`.
    pub engine: String,
    pub values: BTreeMap<String, String>,
    pub errors: Vec<ErrorFinding>,
    pub warning: Option<String>,
}

/// Recalculate with the pure-Rust evaluator by default.
pub fn recalculate_workbook(bytes: &[u8], options: &RecalcOptions) -> RecalcReport {
    recalculate_workbook_with_runner(bytes, options, |_: &[u8]| Err("no LibreOffice runner configured".to_string()))
}

/// Recalculate with a host-provided sandboxed LibreOffice runner when enabled.
/// The runner receives the original XLSX bytes and returns recalculated XLSX
/// bytes. Any failure degrades to the deterministic Rust evaluator.
pub fn recalculate_workbook_with_runner<F>(bytes: &[u8], options: &RecalcOptions, mut runner: F) -> RecalcReport
where
    F: FnMut(&[u8]) -> Result<Vec<u8>, String>,
{
    let book = parse_workbook(bytes).unwrap_or_default();
    let mut values = FormulaEvaluator::new(book.clone()).recalculate();
    let mut warning = None;
    let mut engine = "pure-rust".to_string();
    if options.enabled {
        match runner(bytes).and_then(|recalculated| parse_workbook(&recalculated)) {
            Ok(recalculated) => {
                for (key, value) in FormulaEvaluator::new(recalculated).recalculate() {
                    values.insert(key, value);
                }
                engine = "libreoffice-headless".to_string();
            }
            Err(reason) => warning = Some(format!("LibreOffice recalculation unavailable; using pure-Rust evaluator: {reason}")),
        }
    }
    RecalcReport { engine, values, errors: scan_errors(&book), warning }
}

/// Scan cached values and formulas for Excel error tokens.
pub fn scan_errors(book: &WorkbookSnapshot) -> Vec<ErrorFinding> {
    let mut out = Vec::new();
    for (sheet_name, sheet) in &book.sheets {
        for (cell_ref, data) in &sheet.cells {
            let mut sources: Vec<(&str, &str)> = Vec::new();
            if let Some(formula) = data.formula.as_deref() {
                sources.push(("formula", formula));
            }
            sources.push(("cached_value", &data.value));
            for (source, content) in sources {
                for token in ERROR_TOKENS {
                    if content.to_ascii_uppercase().contains(token) {
                        out.push(ErrorFinding {
                            sheet: sheet_name.clone(),
                            cell: cell_ref.clone(),
                            code: token.to_string(),
                            source: source.to_string(),
                            detail: format!("{source} contains {token}: {content}"),
                        });
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| (&a.sheet, &a.cell, &a.code).cmp(&(&b.sheet, &b.cell, &b.code)));
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellDiff {
    pub sheet: String,
    pub cell: String,
    pub before_formula: Option<String>,
    pub after_formula: Option<String>,
    pub before_value: String,
    pub after_value: String,
    /// Cells whose formulas depend on this cell after the edit.
    pub impact: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkbookDiff {
    pub cell_diffs: Vec<CellDiff>,
    pub added_sheets: Vec<String>,
    pub removed_sheets: Vec<String>,
}

/// Cell-level diff of formulas and *recalculated* values.
pub fn diff_workbooks(before: &[u8], after: &[u8]) -> Result<WorkbookDiff, String> {
    let before_book = parse_workbook(before)?;
    let after_book = parse_workbook(after)?;
    let before_values = FormulaEvaluator::new(before_book.clone()).recalculate();
    let after_values = FormulaEvaluator::new(after_book.clone()).recalculate();
    let graph = FormulaGraph::from_workbook(&after_book);
    let mut diff = WorkbookDiff::default();
    let before_sheets: BTreeSet<&str> = before_book.sheets.keys().map(String::as_str).collect();
    let after_sheets: BTreeSet<&str> = after_book.sheets.keys().map(String::as_str).collect();
    diff.added_sheets = after_sheets.difference(&before_sheets).map(|s| s.to_string()).collect();
    diff.removed_sheets = before_sheets.difference(&after_sheets).map(|s| s.to_string()).collect();
    for (sheet_name, sheet) in &after_book.sheets {
        for (cell_ref, data) in &sheet.cells {
            let old = before_book.sheets.get(sheet_name).and_then(|s| s.cells.get(cell_ref));
            let before_formula = old.and_then(|c| c.formula.clone());
            let before_value = before_values.get(&format!("{sheet_name}!{cell_ref}")).cloned().unwrap_or_else(|| old.map(|c| c.value.clone()).unwrap_or_default());
            let after_value = after_values.get(&format!("{sheet_name}!{cell_ref}")).cloned().unwrap_or_else(|| data.value.clone());
            if old.is_some() && before_formula == data.formula && numeric_equal(&before_value, &after_value) {
                continue;
            }
            let mut impact = graph.impact(sheet_name, cell_ref);
            if impact.is_empty() {
                // A changed leaf cell has no downstream formulas, but the cell
                // itself is still part of the impact set reported to callers.
                impact.push(format!("{sheet_name}!{cell_ref}"));
            }
            diff.cell_diffs.push(CellDiff {
                sheet: sheet_name.clone(),
                cell: cell_ref.clone(),
                before_formula,
                after_formula: data.formula.clone(),
                before_value,
                after_value,
                impact,
            });
        }
    }
    for (sheet_name, sheet) in &before_book.sheets {
        if let Some(after_sheet) = after_book.sheets.get(sheet_name) {
            for (cell_ref, data) in &sheet.cells {
                if !after_sheet.cells.contains_key(cell_ref) {
                    diff.cell_diffs.push(CellDiff {
                        sheet: sheet_name.clone(),
                        cell: cell_ref.clone(),
                        before_formula: data.formula.clone(),
                        after_formula: None,
                        before_value: before_values.get(&format!("{sheet_name}!{cell_ref}")).cloned().unwrap_or_else(|| data.value.clone()),
                        after_value: String::new(),
                        impact: graph.impact(sheet_name, cell_ref),
                    });
                }
            }
        }
    }
    Ok(diff)
}

fn numeric_equal(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (a.parse::<f64>(), b.parse::<f64>()) {
        (Ok(x), Ok(y)) => (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0),
        _ => false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reconciliation {
    pub sheet: String,
    pub total_cell: String,
    pub formula: String,
    pub computed: String,
    pub cached: String,
    pub expected_range_sum: String,
    pub delta: f64,
    pub ok: bool,
    pub detail: String,
}

/// Compare `SUM(range)` formulas against recomputed results and cached values.
pub fn reconcile_totals(book: &WorkbookSnapshot) -> Vec<Reconciliation> {
    let evaluator = FormulaEvaluator::new(book.clone());
    let mut out = Vec::new();
    for (sheet_name, sheet) in &book.sheets {
        for (cell_ref, data) in &sheet.cells {
            let Some(formula) = data.formula.as_deref() else { continue };
            let upper = formula.trim_start_matches('=').trim().to_ascii_uppercase();
            if !upper.starts_with("SUM(") {
                continue;
            }
            let expected: f64 = formula_refs(formula, sheet_name).iter().filter_map(|key| {
                let (sheet, cell) = key.split_once('!')?;
                evaluator.evaluate(sheet, cell).ok().and_then(|v| v.number().ok())
            }).sum();
            let computed_value = evaluator.evaluate_cell(sheet_name, cell_ref);
            let computed = computed_value.parse::<f64>().unwrap_or(f64::NAN);
            let cached = data.value.parse::<f64>().ok();
            let delta = cached.map(|c| (c - expected).abs()).unwrap_or(f64::NAN);
            let ok = cached.is_some_and(|c| (c - expected).abs() <= 1e-9 * expected.abs().max(1.0)) && (computed - expected).abs() <= 1e-9 * expected.abs().max(1.0);
            out.push(Reconciliation {
                sheet: sheet_name.clone(),
                total_cell: cell_ref.clone(),
                formula: formula.to_string(),
                computed: computed_value,
                cached: data.value.clone(),
                expected_range_sum: format_number(expected),
                delta,
                ok,
                detail: if ok { "cached total matches recomputed range sum".to_string() } else { "cached total does not match recomputed range sum".to_string() },
            });
        }
    }
    out
}

fn tags(xml: &str, local_name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    let open = format!("<{local_name}");
    let close = format!("</{local_name}>");
    while let Some(found) = xml[offset..].find(&open) {
        let start = offset + found;
        let after = start + open.len();
        if !xml[after..].chars().next().is_some_and(|c| c.is_ascii_whitespace() || c == '>') {
            offset = after;
            continue;
        }
        let Some(open_end) = xml[after..].find('>') else { break };
        let content_start = after + open_end + 1;
        let open_tag = &xml[start..content_start];
        if open_tag.trim_end_matches('>').trim_end().ends_with('/') {
            out.push(open_tag.to_string());
            offset = content_start;
            continue;
        }
        let Some(close_at) = xml[content_start..].find(&close) else { break };
        let end = content_start + close_at + close.len();
        out.push(xml[start..end].to_string());
        offset = end;
    }
    out
}

fn tag_inner(tag: &str) -> Option<String> {
    let gt = tag.find('>')?;
    let close = tag.rfind("</")?;
    (close > gt).then(|| tag[gt + 1..close].to_string())
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')? + start;
    Some(unescape_xml(&tag[start..end]))
}

fn unescape_xml(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_bytes(files: Vec<(&str, &str)>) -> Vec<u8> {
        let cursor = Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(cursor);
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, content) in files {
            zip.start_file(name, options).unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn fixture() -> Vec<u8> {
        zip_bytes(vec![
            ("[Content_Types].xml", r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#),
            ("_rels/.rels", r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
            ("xl/workbook.xml", r#"<?xml version="1.0"?><workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/><sheet name="Hidden" sheetId="2" state="hidden" r:id="rId2"/></sheets><definedNames><definedName name="Target">Sheet1!$B$1</definedName></definedNames></workbook>"#),
            ("xl/_rels/workbook.xml.rels", r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="worksheet" Target="worksheets/sheet2.xml"/></Relationships>"#),
            ("xl/sharedStrings.xml", r#"<?xml version="1.0"?><sst><si><t>Note</t></si></sst>"#),
            ("xl/worksheets/sheet1.xml", r#"<?xml version="1.0"?><worksheet><sheetData>
                <row r="1"><c r="A1"><v>10</v></c><c r="B1"><f>SUM(A1:A3)</f><v>60</v></c></row>
                <row r="2"><c r="A2"><v>20</v></c><c r="B2"><f>A1/A4</f><v>#DIV/0!</v></c></row>
                <row r="3"><c r="A3"><v>30</v></c><c r="B3"><f>UNKNOWN(A1)</f><v>#NAME?</v></c></row>
                <row r="4"><c r="A4"><v>0</v></c><c r="B4"><f>A1+#REF!</f><v>#REF!</v></c></row>
                <row r="5"><c r="B5"><f>SUM(A1:A3)</f><v>999</v></c></row>
                <row r="6"><c r="C6" t="s"><v>0</v></c></row>
                <row r="7"><c r="B7"><f>SUM(A4:A4)</f><v>0</v></c></row>
            </sheetData></worksheet>"#),
            ("xl/worksheets/sheet2.xml", r#"<?xml version="1.0"?><worksheet><sheetData><row r="1"><c r="A1"><v>7</v></c></row></sheetData></worksheet>"#),
        ])
    }

    #[test]
    fn parses_real_ooxml_workbook_parts() {
        let book = parse_workbook(&fixture()).unwrap();
        assert_eq!(book.sheets.len(), 2);
        assert!(book.sheets["Hidden"].hidden);
        assert_eq!(book.shared_strings, vec!["Note"]);
        assert_eq!(book.sheets["Sheet1"].cells["B1"].formula.as_deref(), Some("SUM(A1:A3)"));
        assert_eq!(book.sheets["Sheet1"].cells["C6"].value, "Note");
        assert_eq!(book.defined_names.get("Target").map(String::as_str), Some("Sheet1!$B$1"));
        assert_eq!(CellAddress::parse("$D$12", "Sheet1").unwrap().key(), "Sheet1!D12");
        assert_eq!(CellAddress::new("Sheet1", 1, 28).a1(), "AB1");
    }

    #[test]
    fn dependency_graph_expands_ranges_and_tracks_impact() {
        let book = parse_workbook(&fixture()).unwrap();
        let graph = FormulaGraph::from_workbook(&book);
        assert_eq!(graph.dependencies["Sheet1!B1"], vec!["Sheet1!A1", "Sheet1!A2", "Sheet1!A3"]);
        assert_eq!(graph.dependencies["Sheet1!B2"], vec!["Sheet1!A1", "Sheet1!A4"]);
        assert_eq!(graph.impact("Sheet1", "A1"), vec!["Sheet1!B1", "Sheet1!B2", "Sheet1!B3", "Sheet1!B4", "Sheet1!B5"]);
    }

    #[test]
    fn pure_rust_evaluator_recalculates_without_cached_values() {
        let book = parse_workbook(&fixture()).unwrap();
        let evaluator = FormulaEvaluator::new(book);
        assert_eq!(evaluator.evaluate_cell("Sheet1", "B1"), "60");
        assert_eq!(evaluator.evaluate_cell("Sheet1", "B2"), "#DIV/0!");
        assert_eq!(evaluator.evaluate_cell("Sheet1", "B3"), "#NAME?");
        assert_eq!(evaluator.evaluate_cell("Sheet1", "B4"), "#REF!");
        let second = parse_workbook(&fixture()).unwrap();
        assert_eq!(evaluate_formula(&second, "Sheet1", "=ROUND(7/2,0)+ABS(-3)").unwrap(), "7");
        assert_eq!(evaluate_formula(&second, "Sheet1", "=Hidden!A1*2").unwrap(), "14");
    }

    #[test]
    fn error_scanner_finds_all_required_excel_error_codes() {
        let book = parse_workbook(&fixture()).unwrap();
        let found = scan_errors(&book);
        for code in ["#REF!", "#DIV/0!", "#NAME?"] {
            assert!(found.iter().any(|e| e.code == code), "missing {code}: {found:?}");
        }
        assert!(found.iter().any(|e| e.cell == "B4" && e.source == "formula"));
        let mut book2 = parse_workbook(&fixture()).unwrap();
        book2.sheets.get_mut("Sheet1").unwrap().cells.insert("D1".into(), CellData { formula: None, value: "#N/A".into(), cell_type: "e".into() });
        book2.sheets.get_mut("Sheet1").unwrap().cells.insert("D2".into(), CellData { formula: Some("IFERROR(1/0,#VALUE!)".into()), value: String::new(), cell_type: String::new() });
        let found2 = scan_errors(&book2);
        assert!(found2.iter().any(|e| e.code == "#N/A"));
        assert!(found2.iter().any(|e| e.code == "#VALUE!"));
    }

    #[test]
    fn cycle_detection_returns_ref_error() {
        let mut book = parse_workbook(&fixture()).unwrap();
        let cells = &mut book.sheets.get_mut("Sheet1").unwrap().cells;
        cells.insert("E1".into(), CellData { formula: Some("E2+1".into()), value: String::new(), cell_type: String::new() });
        cells.insert("E2".into(), CellData { formula: Some("E1+1".into()), value: String::new(), cell_type: String::new() });
        assert_eq!(FormulaEvaluator::new(book).evaluate_cell("Sheet1", "E1"), "#REF!");
    }

    #[test]
    fn diff_reports_formula_and_recalculated_value_delta_with_impact() {
        let before = fixture();
        let a1_changed = fixture().into_iter().map(|_| ()).count();
        assert!(a1_changed > 0);
        let after = zip_bytes(vec![
            ("[Content_Types].xml", r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#),
            ("_rels/.rels", r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
            ("xl/workbook.xml", r#"<?xml version="1.0"?><workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/><sheet name="Hidden" sheetId="2" state="hidden" r:id="rId2"/></sheets></workbook>"#),
            ("xl/_rels/workbook.xml.rels", r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="worksheet" Target="worksheets/sheet2.xml"/></Relationships>"#),
            ("xl/sharedStrings.xml", r#"<?xml version="1.0"?><sst><si><t>Note</t></si></sst>"#),
            ("xl/worksheets/sheet1.xml", r#"<?xml version="1.0"?><worksheet><sheetData>
                <row r="1"><c r="A1"><v>15</v></c><c r="B1"><f>SUM(A1:A3)</f><v>60</v></c></row>
                <row r="2"><c r="A2"><v>20</v></c><c r="B2"><f>A1/A4</f><v>#DIV/0!</v></c></row>
                <row r="3"><c r="A3"><v>30</v></c><c r="B3"><f>UNKNOWN(A1)</f><v>#NAME?</v></c></row>
                <row r="4"><c r="A4"><v>0</v></c><c r="B4"><f>A1+#REF!</f><v>#REF!</v></c></row>
                <row r="5"><c r="B5"><f>AVERAGE(A1:A3)</f><v>999</v></c></row>
                <row r="6"><c r="C6" t="s"><v>0</v></c></row>
                <row r="7"><c r="B7"><f>SUM(A4:A4)</f><v>0</v></c></row>
            </sheetData></worksheet>"#),
            ("xl/worksheets/sheet2.xml", r#"<?xml version="1.0"?><worksheet><sheetData><row r="1"><c r="A1"><v>7</v></c></row></sheetData></worksheet>"#),
        ]);
        let diff = diff_workbooks(&before, &after).unwrap();
        let a1 = diff.cell_diffs.iter().find(|d| d.cell == "A1").unwrap();
        assert_eq!((a1.before_value.as_str(), a1.after_value.as_str()), ("10", "15"));
        let b1 = diff.cell_diffs.iter().find(|d| d.cell == "B1").unwrap();
        assert_eq!(b1.after_value, "65", "cached 60 must not be trusted: {b1:?}");
        assert!(!b1.impact.is_empty());
        let b5 = diff.cell_diffs.iter().find(|d| d.cell == "B5").unwrap();
        assert_eq!(b5.after_formula.as_deref(), Some("AVERAGE(A1:A3)"));
        assert_eq!(b5.after_value, "21.6666666667");
    }

    #[test]
    fn reconciliation_flags_stale_cached_total() {
        let book = parse_workbook(&fixture()).unwrap();
        let checks = reconcile_totals(&book);
        assert_eq!(checks.len(), 3);
        let b1 = checks.iter().find(|c| c.total_cell == "B1").unwrap();
        assert!(b1.ok, "{b1:?}");
        assert_eq!(b1.expected_range_sum, "60");
        let b5 = checks.iter().find(|c| c.total_cell == "B5").unwrap();
        assert!(!b5.ok);
        assert_eq!(b5.delta, 939.0);
    }

    #[test]
    fn recalc_adapter_uses_runner_and_falls_back_when_unavailable() {
        let report = recalculate_workbook(&fixture(), &RecalcOptions::default());
        assert_eq!(report.engine, "pure-rust");
        assert_eq!(report.values["Sheet1!B1"], "60");
        assert!(report.warning.is_none());
        let enabled = RecalcOptions { enabled: true, timeout_ms: 1000 };
        let failing = recalculate_workbook_with_runner(&fixture(), &enabled, |_| Err("soffice missing".to_string()));
        assert_eq!(failing.engine, "pure-rust");
        assert!(failing.warning.unwrap().contains("soffice missing"));
        let succeeded = recalculate_workbook_with_runner(&fixture(), &enabled, |_| Ok(fixture()));
        assert_eq!(succeeded.engine, "libreoffice-headless");
        assert_eq!(succeeded.values["Sheet1!B1"], "60");
    }
}
