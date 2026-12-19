/**
 * Pure, deterministic conversions from a chat answer to a Studio artifact
 * (D01 one-click handoff) and to clipboard payloads (D03 clean copy).
 *
 * "No extra model call": every helper here is string surgery against the
 * already-generated assistant text. Nothing in this module touches the
 * network, the store, the DOM, or a provider — the same input always yields
 * the same output, which is what makes the handoff/copy regressions in
 * `scripts/test-frontend-props.mjs` deterministic.
 *
 * Payload shapes match the existing studios exactly:
 *  - Doc:    `JSON.stringify({ html })`
 *  - Sheet:  `JSON.stringify({ sheets: [{ name, rows }] })`
 *  - Slides: `JSON.stringify({ theme, slides: [{ id, title, bullets, html }] })`
 */

export type StudioHandoffTarget = "doc" | "sheet" | "slides";
export type ContentKind = "prose" | "table" | "outline";

export interface SourceTurn {
  messageId: string;
  conversationId?: string | null;
}

export interface MarkdownTable {
  headers: string[];
  alignments: ("left" | "center" | "right")[];
  rows: string[][];
  /** Character offset of the header line in the source content. */
  startOffset: number;
}

export interface OutlineSection {
  title: string;
  level: number;
  bullets: string[];
}

export interface ContentAnalysis {
  kind: ContentKind;
  hasTable: boolean;
  hasOutline: boolean;
  tables: MarkdownTable[];
  outline: OutlineSection[];
  title: string;
}

export interface StudioHandoff {
  target: StudioHandoffTarget;
  /** Artifact `kind` string understood by the store (`doc`/`sheet`/`slides`). */
  kind: StudioHandoffTarget;
  title: string;
  contentJson: string;
  /** Clean Markdown rendering of the same handoff (incl. source backlink). */
  markdown: string;
  sourceMessageId: string;
  sourceConversationId: string | null;
  backlinkHref: string;
  analysis: ContentAnalysis;
}

export interface CleanCopy {
  plainText: string;
  html: string;
}

// ---------------------------------------------------------------------------
// Inline Markdown (shared by plain-text, HTML, and cell rendering)
// ---------------------------------------------------------------------------

const HTML_ESCAPES: Record<string, string> = {
  "&": "&amp;",
  "<": "&lt;",
  ">": "&gt;",
  '"': "&quot;",
  "'": "&#39;",
};

export function escapeHtml(text: string): string {
  return text.replace(/[&<>"']/g, (ch) => HTML_ESCAPES[ch] ?? ch);
}

/** Link destination safe to emit as an href, or null for unsafe schemes. */
function safeHref(raw: string): string | null {
  const href = raw.trim();
  if (!href) return null;
  if (/^(https?:\/\/|mailto:|#|\/)/i.test(href)) return href;
  if (/^[a-z][a-z0-9+.-]*:/i.test(href)) return null; // javascript:, data:, vbscript:, …
  return href; // relative path
}

/**
 * Render inline Markdown to plain text. Links keep their destination
 * (`label <url>` when the label differs) so a plain-text paste never loses
 * a citation; images keep alt + src; code/emphasis markers are unwrapped.
 */
export function inlineToPlain(text: string): string {
  let out = text;
  // Autolinks <https://…> / <user@example.com> (before links, so `<url>`
  // produced by link conversion below is preserved verbatim).
  out = out.replace(/<((?:https?:\/\/|mailto:)[^>\s]+)>/g, "$1");
  // Images (before links, since image syntax contains link syntax).
  out = out.replace(/!\[([^\]]*)\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g, (_m, alt: string, src: string) => {
    const srcText = inlineToPlain(src.trim());
    return alt ? (alt === srcText ? alt : `${alt} <${srcText}>`) : srcText;
  });
  out = out.replace(/\[([^\]]+)\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g, (_m, label: string, url: string) => {
    const clean = inlineToPlain(label).trim();
    const dest = url.trim();
    return clean && clean !== dest ? `${clean} <${dest}>` : dest || clean;
  });
  // Reference-style links [label][id] keep the label; the definition line
  // (if present elsewhere in the answer) is preserved as its own line.
  out = out.replace(/\[([^\]]+)\]\[[^\]]*\]/g, "$1");
  // Inline code, bold/italic/strikethrough markers, escaped punctuation.
  out = out.replace(/`([^`]+)`/g, "$1");
  out = out.replace(/(\*\*|__)([\s\S]*?)\1/g, "$2");
  out = out.replace(/~~([\s\S]*?)~~/g, "$1");
  out = out.replace(/(\*|_)([^*_]+?)\1/g, "$2");
  out = out.replace(/\\([\\`*_{}[\]()#+\-.!|>])/g, "$1");
  return out;
}

/** Render inline Markdown to sanitized HTML (links restricted to safe schemes). */
export function inlineToHtml(text: string): string {
  const codeSpans: string[] = [];
  let out = text.replace(/`([^`]+)`/g, (_m, code: string) => {
    codeSpans.push(`<code>${escapeHtml(code)}</code>`);
    return `\u0000${codeSpans.length - 1}\u0000`;
  });
  out = escapeHtml(out);
  // Links — run after escaping so quotes in destinations are already &quot;.
  out = out.replace(/\[([^\]]+)\]\(([^)\s]+)(?:\s+&quot;[^&]*&quot;)?\)/g, (_m, label: string, url: string) => {
    const dest = url.replace(/&amp;/g, "&").trim();
    const href = safeHref(dest);
    return href ? `<a href="${escapeHtml(href)}">${label}</a>` : label;
  });
  out = out.replace(/!\[([^\]]*)\]\(([^)\s]+)(?:\s+&quot;[^&]*&quot;)?\)/g, (_m, alt: string, src: string) => {
    const srck = safeHref(src.replace(/&amp;/g, "&").trim());
    return srck ? `<img alt="${alt}" src="${escapeHtml(srck)}">` : alt;
  });
  out = out.replace(/&lt;((?:https?:\/\/|mailto:)[^&\s]+)&gt;/g, (_m, url: string) => {
    const href = safeHref(url.replace(/&amp;/g, "&"));
    return href ? `<a href="${escapeHtml(href)}">${url}</a>` : url;
  });
  out = out.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");
  out = out.replace(/__([^_]+)__/g, "<strong>$1</strong>");
  out = out.replace(/\*([^*\n]+)\*/g, "<em>$1</em>");
  out = out.replace(/(^|[^*])_([^_\n]+)_/g, "$1<em>$2</em>");
  out = out.replace(/~~([^~]+)~~/g, "<del>$1</del>");
  out = out.replace(/\u0000(\d+)\u0000/g, (_m, i: string) => codeSpans[Number(i)] ?? "");
  return out;
}

// ---------------------------------------------------------------------------
// Block parsing (fences, headings, lists, tables, quotes)
// ---------------------------------------------------------------------------

interface BlockInfo {
  kind: "heading" | "list" | "table" | "code" | "quote" | "hr" | "paragraph" | "footnoteDef";
  startLine: number;
  lines: string[];
}

function splitTableRow(line: string): string[] {
  const cells: string[] = [];
  let cell = "";
  let escaped = false;
  const body = line.trim().replace(/^\|/, "").replace(/\|$/, "");
  for (const ch of body) {
    if (escaped) {
      cell += ch;
      escaped = false;
    } else if (ch === "\\") {
      escaped = true;
    } else if (ch === "|") {
      cells.push(cell.trim());
      cell = "";
    } else {
      cell += ch;
    }
  }
  cells.push(cell.trim());
  return cells;
}

function isTableSeparator(line: string): boolean {
  const trimmed = line.trim();
  if (!trimmed.includes("|") && !/^-{3,}$/.test(trimmed.replace(/:/g, ""))) return false;
  const cells = splitTableRow(trimmed);
  return cells.length > 0 && cells.every((c) => /^:?-{1,}:?$/.test(c));
}

function parseAlignments(separatorLine: string): ("left" | "center" | "right")[] {
  return splitTableRow(separatorLine).map((c) => {
    if (c.startsWith(":") && c.endsWith(":")) return "center" as const;
    if (c.endsWith(":")) return "right" as const;
    return "left" as const;
  });
}

export function parseMarkdownTables(content: string): MarkdownTable[] {
  const lines = (content ?? "").split(/\r?\n/);
  const tables: MarkdownTable[] = [];
  let offset = 0;
  const offsets: number[] = [];
  for (const line of lines) {
    offsets.push(offset);
    offset += line.length + 1;
  }
  let inFence = false;
  for (let i = 0; i + 1 < lines.length; i += 1) {
    const line = lines[i];
    if (/^\s*```/.test(line)) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    if (!line.includes("|")) continue;
    if (!isTableSeparator(lines[i + 1])) continue;
    const headers = splitTableRow(line).map((c) => inlineToPlain(c));
    const alignments = parseAlignments(lines[i + 1]);
    const rows: string[][] = [];
    let j = i + 2;
    while (j < lines.length && lines[j].trim() !== "" && lines[j].includes("|")) {
      const cells = splitTableRow(lines[j]).map((c) => inlineToPlain(c));
      while (cells.length < headers.length) cells.push("");
      rows.push(cells.slice(0, Math.max(headers.length, cells.length)));
      j += 1;
    }
    tables.push({ headers, alignments, rows, startOffset: offsets[i] ?? 0 });
    i = j - 1;
  }
  return tables;
}

const HEADING_RE = /^(#{1,6})\s+(.+?)\s*#*\s*$/;
const LIST_ITEM_RE = /^(\s*)([-*+]|\d+[.)])\s+(.*)$/;
const FOOTNOTE_DEF_RE = /^\[\^([^\]]+)\]:\s*(.*)$/;

export function parseOutline(content: string): OutlineSection[] {
  const sections: OutlineSection[] = [];
  let current: OutlineSection | null = null;
  let inFence = false;
  let preambleTitle = "";
  for (const line of (content ?? "").split(/\r?\n/)) {
    if (/^\s*```/.test(line)) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    const heading = line.match(HEADING_RE);
    if (heading) {
      current = {
        title: inlineToPlain(heading[2]).trim() || "Untitled section",
        level: heading[1].length,
        bullets: [],
      };
      sections.push(current);
      continue;
    }
    const item = line.match(LIST_ITEM_RE);
    if (item) {
      const text = inlineToPlain(item[3]).trim();
      if (!text) continue;
      if (!current) {
        current = { title: preambleTitle || "Outline", level: 1, bullets: [] };
        sections.push(current);
      }
      current.bullets.push(text);
      continue;
    }
    if (!preambleTitle && line.trim() && !line.trim().startsWith("|")) {
      preambleTitle = inlineToPlain(line.trim()).slice(0, 80);
    }
  }
  const withBullets = sections.filter((s) => s.bullets.length > 0);
  const headingSections = sections.filter((s) => s.level <= 2);
  if (headingSections.length >= 2 && withBullets.length > 0) {
    // A leading `# Title` with no bullets of its own is the document title,
    // not a slide — drop it when real sections follow.
    const [first, ...rest] = headingSections;
    if (first.level === 1 && first.bullets.length === 0 && rest.some((s) => s.bullets.length > 0)) {
      return rest;
    }
    return headingSections;
  }
  if (withBullets.length > 0) return sections;
  return [];
}

export function deriveTitle(content: string, fallback = "Untitled handoff"): string {
  for (const line of (content ?? "").split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("|") || /^\s*```/.test(trimmed)) continue;
    const heading = trimmed.match(HEADING_RE);
    const text = inlineToPlain(heading ? heading[2] : trimmed.replace(/^[-*+>]\s*/, "").replace(/^\d+[.)]\s*/, "")).trim();
    if (!text) continue;
    return text.length > 80 ? `${text.slice(0, 77).trimEnd()}…` : text;
  }
  return fallback;
}

/**
 * Classify an assistant answer: a Markdown table, an outline (headings
 * and/or a real list), or plain prose. `kind` is the earliest structural
 * signal in the text; `hasTable`/`hasOutline` stay set independently so a
 * mixed answer can hand off both ways.
 */
export function analyzeAssistantContent(content: string): ContentAnalysis {
  const text = content ?? "";
  const tables = parseMarkdownTables(text);
  const outline = parseOutline(text);
  const hasTable = tables.length > 0;
  const headingCount = text
    .split(/\r?\n/)
    .filter((l) => HEADING_RE.test(l) && !/^\s*```/.test(l)).length;
  const listCount = text.split(/\r?\n/).filter((l) => LIST_ITEM_RE.test(l)).length;
  const hasOutline = outline.length > 0 && (headingCount >= 2 || listCount >= 3 || (headingCount >= 1 && listCount >= 1));

  let kind: ContentKind = "prose";
  if (hasTable && hasOutline) {
    const firstTable = tables[0].startOffset;
    const firstHeadingAt = text.search(/^#{1,6}\s/m);
    const firstListAt = text.search(/^\s*(?:[-*+]|\d+[.)])\s/m);
    const firstOutlineAt = Math.min(
      firstHeadingAt === -1 ? Number.MAX_SAFE_INTEGER : firstHeadingAt,
      firstListAt === -1 ? Number.MAX_SAFE_INTEGER : firstListAt,
    );
    kind = firstTable <= firstOutlineAt ? "table" : "outline";
  } else if (hasTable) {
    kind = "table";
  } else if (hasOutline) {
    kind = "outline";
  }
  return { kind, hasTable, hasOutline, tables, outline, title: deriveTitle(text) };
}

// ---------------------------------------------------------------------------
// Backlink + block conversion
// ---------------------------------------------------------------------------

export function buildSourceBacklink(source: SourceTurn): { href: string; label: string } {
  const messageId = encodeURIComponent(source.messageId ?? "");
  const href = source.conversationId
    ? `kotoba://chat/${encodeURIComponent(source.conversationId)}/${messageId}`
    : `kotoba://message/${messageId}`;
  return { href, label: "Open source chat turn" };
}

function parseBlocks(content: string): BlockInfo[] {
  const lines = (content ?? "").split(/\r?\n/);
  const blocks: BlockInfo[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (!line.trim()) {
      i += 1;
      continue;
    }
    if (/^\s*```/.test(line)) {
      const body: string[] = [];
      i += 1;
      while (i < lines.length && !/^\s*```/.test(lines[i])) {
        body.push(lines[i]);
        i += 1;
      }
      i += 1; // closing fence (or EOF)
      blocks.push({ kind: "code", startLine: 0, lines: body });
      continue;
    }
    const heading = line.match(HEADING_RE);
    if (heading) {
      blocks.push({ kind: "heading", startLine: i, lines: [line] });
      i += 1;
      continue;
    }
    if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(line)) {
      blocks.push({ kind: "hr", startLine: i, lines: [line] });
      i += 1;
      continue;
    }
    if (line.includes("|") && i + 1 < lines.length && isTableSeparator(lines[i + 1])) {
      const body = [line, lines[i + 1]];
      i += 2;
      while (i < lines.length && lines[i].trim() !== "" && lines[i].includes("|")) {
        body.push(lines[i]);
        i += 1;
      }
      blocks.push({ kind: "table", startLine: i, lines: body });
      continue;
    }
    if (FOOTNOTE_DEF_RE.test(line.trim())) {
      blocks.push({ kind: "footnoteDef", startLine: i, lines: [line.trim()] });
      i += 1;
      continue;
    }
    if (LIST_ITEM_RE.test(line)) {
      const body: string[] = [];
      while (i < lines.length && (LIST_ITEM_RE.test(lines[i]) || (lines[i].trim() !== "" && /^\s{2,}\S/.test(lines[i])))) {
        body.push(lines[i]);
        i += 1;
      }
      blocks.push({ kind: "list", startLine: i, lines: body });
      continue;
    }
    if (/^\s*>/.test(line)) {
      const body: string[] = [];
      while (i < lines.length && /^\s*>/.test(lines[i])) {
        body.push(lines[i].replace(/^\s*>\s?/, ""));
        i += 1;
      }
      blocks.push({ kind: "quote", startLine: i, lines: body });
      continue;
    }
    const body: string[] = [line];
    i += 1;
    while (
      i < lines.length &&
      lines[i].trim() !== "" &&
      !HEADING_RE.test(lines[i]) &&
      !LIST_ITEM_RE.test(lines[i]) &&
      !/^\s*```/.test(lines[i]) &&
      !/^\s*>/.test(lines[i]) &&
      !(lines[i].includes("|") && i + 1 < lines.length && isTableSeparator(lines[i + 1]))
    ) {
      body.push(lines[i]);
      i += 1;
    }
    blocks.push({ kind: "paragraph", startLine: i, lines: body });
  }
  return blocks;
}

function tableFromLines(lines: string[]): { headers: string[]; rows: string[][] } {
  const headers = splitTableRow(lines[0]);
  const rows = lines.slice(2).map((l) => {
    const cells = splitTableRow(l);
    while (cells.length < headers.length) cells.push("");
    return cells;
  });
  return { headers, rows };
}

// ---------------------------------------------------------------------------
// D03 — clean copy (plain text + sanitized HTML, no UI labels / fences)
// ---------------------------------------------------------------------------

/** Markdown answer → clean plain text (links, lists, tables preserved semantically). */
export function toPlainText(content: string): string {
  const out: string[] = [];
  for (const block of parseBlocks(content ?? "")) {
    if (block.kind === "code") {
      out.push(...block.lines);
    } else if (block.kind === "heading") {
      out.push(inlineToPlain(block.lines[0].replace(HEADING_RE, "$2")).trim());
    } else if (block.kind === "hr") {
      out.push("---");
    } else if (block.kind === "table") {
      const { headers, rows } = tableFromLines(block.lines);
      out.push(headers.map((c) => inlineToPlain(c)).join("\t"));
      for (const row of rows) out.push(row.map((c) => inlineToPlain(c)).join("\t"));
    } else if (block.kind === "list") {
      for (const raw of block.lines) {
        const item = raw.match(LIST_ITEM_RE);
        if (item) {
          const ordered = /^\d/.test(item[2]);
          const indent = "  ".repeat(Math.floor(item[1].replace(/\t/g, "  ").length / 2));
          out.push(`${indent}${ordered ? `${item[2]} ` : "- "}${inlineToPlain(item[3]).trim()}`);
        } else if (raw.trim()) {
          out.push(inlineToPlain(raw.trim()));
        }
      }
    } else if (block.kind === "quote") {
      out.push(block.lines.map((l) => `> ${inlineToPlain(l).trim()}`).join("\n"));
    } else if (block.kind === "footnoteDef") {
      const m = block.lines[0].match(FOOTNOTE_DEF_RE);
      out.push(`[^${m ? m[1] : ""}]: ${inlineToPlain(m ? m[2] : block.lines[0]).trim()}`);
    } else {
      out.push(inlineToPlain(block.lines.join(" ").trim()));
    }
  }
  return out.filter((l) => l !== "").join("\n\n").replace(/\n{3,}/g, "\n\n").trim();
}

function listItemsToHtml(lines: string[]): string {
  // Group by indent depth; nested items render inside their parent <li>.
  interface Item { indent: number; ordered: boolean; text: string }
  const items: Item[] = [];
  for (const raw of lines) {
    const m = raw.match(LIST_ITEM_RE);
    if (m) {
      items.push({
        indent: Math.floor(m[1].replace(/\t/g, "  ").length / 2),
        ordered: /^\d/.test(m[2]),
        text: m[3],
      });
    } else if (items.length > 0 && raw.trim()) {
      items[items.length - 1].text += ` ${raw.trim()}`;
    }
  }
  const render = (from: number, depth: number): { html: string; next: number } => {
    if (from >= items.length) return { html: "", next: from };
    const ordered = items[from].ordered;
    const parts: string[] = [];
    let i = from;
    while (i < items.length && items[i].indent >= depth) {
      if (items[i].indent > depth) break;
      const text = inlineToHtml(items[i].text.trim());
      i += 1;
      let child = "";
      if (i < items.length && items[i].indent > depth) {
        const nested = render(i, items[i].indent);
        child = nested.html;
        i = nested.next;
      }
      parts.push(`<li>${text}${child}</li>`);
    }
    const tag = ordered ? "ol" : "ul";
    return { html: `<${tag}>${parts.join("")}</${tag}>`, next: i };
  };
  return items.length ? render(0, items[0].indent).html : "";
}

/** Markdown answer → sanitized HTML (only safe links, no stray code fences). */
export function toSanitizedHtml(content: string): string {
  const out: string[] = [];
  for (const block of parseBlocks(content ?? "")) {
    if (block.kind === "code") {
      out.push(`<pre><code>${escapeHtml(block.lines.join("\n"))}</code></pre>`);
    } else if (block.kind === "heading") {
      const m = block.lines[0].match(HEADING_RE);
      const level = Math.min(6, m ? m[1].length : 2);
      out.push(`<h${level}>${inlineToHtml(m ? m[2] : block.lines[0])}</h${level}>`);
    } else if (block.kind === "hr") {
      out.push("<hr>");
    } else if (block.kind === "table") {
      const { headers, rows } = tableFromLines(block.lines);
      const head = `<thead><tr>${headers.map((h) => `<th>${inlineToHtml(h)}</th>`).join("")}</tr></thead>`;
      const body = `<tbody>${rows.map((r) => `<tr>${r.map((c) => `<td>${inlineToHtml(c)}</td>`).join("")}</tr>`).join("")}</tbody>`;
      out.push(`<table>${head}${body}</table>`);
    } else if (block.kind === "list") {
      out.push(listItemsToHtml(block.lines));
    } else if (block.kind === "quote") {
      out.push(`<blockquote>${inlineToHtml(block.lines.join(" ").trim())}</blockquote>`);
    } else if (block.kind === "footnoteDef") {
      const m = block.lines[0].match(FOOTNOTE_DEF_RE);
      out.push(`<p>[^${escapeHtml(m ? m[1] : "")}]: ${inlineToHtml(m ? m[2] : "")}</p>`);
    } else {
      out.push(`<p>${inlineToHtml(block.lines.join(" ").trim())}</p>`);
    }
  }
  return out.join("\n");
}

/** D03 clipboard payload: clean plain text plus sanitized formatted HTML. */
export function buildCleanCopy(content: string): CleanCopy {
  return { plainText: toPlainText(content ?? ""), html: toSanitizedHtml(content ?? "") };
}

// ---------------------------------------------------------------------------
// D01 — one-click handoff to Docs / Sheets / Slides (pure conversion)
// ---------------------------------------------------------------------------

function backlinkMarkdown(backlink: { href: string; label: string }): string {
  return `> Source: [${backlink.label}](${backlink.href})`;
}

function backlinkHtml(backlink: { href: string; label: string }, messageId: string): string {
  return `<p data-source-turn="${escapeHtml(messageId)}"><em>Source: <a href="${escapeHtml(backlink.href)}">${escapeHtml(backlink.label)}</a></em></p>`;
}

function slideHtmlFor(section: OutlineSection): string {
  const bullets = section.bullets.map((b) => `<li>${escapeHtml(b)}</li>`).join("");
  return (
    `<div style="width:1280px;height:720px;padding:64px;box-sizing:border-box;display:flex;flex-direction:column;gap:24px">` +
    `<h1 style="font-size:44px;margin:0">${escapeHtml(section.title)}</h1>` +
    (bullets ? `<ul style="font-size:24px;line-height:1.5;margin:0;padding-left:28px">${bullets}</ul>` : "") +
    `</div>`
  );
}

export function buildStudioHandoff(
  content: string,
  target: StudioHandoffTarget,
  source: SourceTurn,
): StudioHandoff {
  const text = content ?? "";
  const analysis = analyzeAssistantContent(text);
  const title = analysis.title;
  const backlink = buildSourceBacklink(source);
  const sourceMessageId = source.messageId ?? "";
  let contentJson: string;
  let markdown: string;

  if (target === "sheet") {
    const table = analysis.tables[0] ?? { headers: ["Content"], rows: [[inlineToPlain(text.trim())]] };
    const rows = [table.headers.map((h) => inlineToPlain(h)), ...table.rows.map((r) => r.map((c) => inlineToPlain(c)))];
    const sheetName = title.slice(0, 31) || "Sheet 1";
    contentJson = JSON.stringify({
      sheets: [
        { name: sheetName, rows },
        {
          name: "Source",
          rows: [
            ["Source turn", backlink.href],
            ["Message id", sourceMessageId],
          ],
        },
      ],
    });
    const mdRows = rows.map((r) => `| ${r.join(" | ")} |`);
    markdown = [
      `| ${table.headers.join(" | ")} |`,
      `| ${table.headers.map(() => "---").join(" | ")} |`,
      ...mdRows.slice(1),
      "",
      backlinkMarkdown(backlink),
    ].join("\n");
  } else if (target === "slides") {
    const sections = analysis.outline.length > 0 ? analysis.outline : [{ title, level: 1, bullets: [] }];
    const slides = sections.map((section, idx) => ({
      id: `slide-${idx + 1}`,
      title: section.title,
      ...(section.bullets.length ? { bullets: section.bullets } : {}),
      notes: `Source turn ${sourceMessageId}`,
      html: slideHtmlFor(section),
    }));
    // Append the backlink to the final slide's notes-bearing HTML footer.
    const last = slides[slides.length - 1];
    if (last) last.html = last.html.replace("</div>", `${backlinkHtml(backlink, sourceMessageId)}</div>`);
    contentJson = JSON.stringify({ theme: "saturn", slides });
    markdown = [
      `# ${title}`,
      "",
      ...sections.flatMap((s) => [`## ${s.title}`, "", ...s.bullets.map((b) => `- ${b}`), ""]),
      backlinkMarkdown(backlink),
    ].join("\n");
  } else {
    const html = `${toSanitizedHtml(text)}${toSanitizedHtml(text) ? "\n" : ""}${backlinkHtml(backlink, sourceMessageId)}`;
    contentJson = JSON.stringify({ html });
    markdown = `${text.trim()}${text.trim() ? "\n\n" : ""}${backlinkMarkdown(backlink)}`;
  }

  return {
    target,
    kind: target,
    title,
    contentJson,
    markdown,
    sourceMessageId,
    sourceConversationId: source.conversationId ?? null,
    backlinkHref: backlink.href,
    analysis,
  };
}
