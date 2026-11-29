#!/usr/bin/env node
/**
 * ui-qa.mjs — Token-efficient CDP QA harness for Kotoba (Tier 1 + 2 + 3).
 *
 * Connects to a WebView2 debug port (default http://127.0.0.1:9222, override
 * with --cdp <url> or QA_CDP_URL) via playwright-core and provides:
 *   snapshot                         compact YAML a11y tree with refs e1..eN
 *   click <ref> | fill <ref> <text>  deterministic interaction by ref
 *   press <key>                      keyboard press on focused page
 *   logs                             console errors/warnings + uncaught errors
 *   viewport <w> <h>                 resize the page viewport
 *   audit [--viewports wXh,...]      geometry/a11y/contrast/overlap/media linter
 *   screenshot --out <path> [--max-width N] [--selector <css>]
 *   --help                           usage
 *
 * Refs are persisted to .qa/last-refs.json so `click`/`fill` resolve after
 * each snapshot without re-snapshotting.
 *
 * Launch target with remote debugging, e.g. (PowerShell):
 *   $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9222"
 *   $env:APP_QA_MODE = "1"
 *   npm run tauri dev
 */
import { chromium } from "playwright-core";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "..");
const REF_FILE = path.join(REPO_ROOT, ".qa", "last-refs.json");

const DEFAULT_CDP = process.env.QA_CDP_URL || "http://127.0.0.1:9222";
const MAX_AUDIT_ELEMENTS = 800;

function printHelp() {
  console.log(`ui-qa — Kotoba CDP QA harness

Usage:
  node scripts/ui-qa.mjs snapshot [--cdp <url>]
  node scripts/ui-qa.mjs click <ref> [--cdp <url>]
  node scripts/ui-qa.mjs fill <ref> <text> [--cdp <url>]
  node scripts/ui-qa.mjs press <key> [--cdp <url>]
  node scripts/ui-qa.mjs reload [--cdp <url>]
  node scripts/ui-qa.mjs logs [--cdp <url>]
  node scripts/ui-qa.mjs viewport <width> <height> [--cdp <url>]
  node scripts/ui-qa.mjs audit [--viewports 1024x700,1440x900,1920x1080] [--cdp <url>]
  node scripts/ui-qa.mjs screenshot --out <path> [--max-width 1280] [--selector <css>] [--cdp <url>]
  node scripts/ui-qa.mjs --help

Flags:
  --cdp <url>        WebView2 debug endpoint (default $QA_CDP_URL or ${DEFAULT_CDP})
  --out <path>       screenshot destination (relative to repo root unless absolute)
  --max-width <n>    max screenshot width in px (default 1280)
  --selector <css>   capture only the matched element
  --viewports <csv>  audit viewport list as WxH pairs

Environment:
  QA_CDP_URL         default CDP endpoint when --cdp is omitted
`);
}

function parseArgs(argv) {
  const args = { command: null, positional: [], cdp: null, out: null, maxWidth: 1280, selector: null, viewports: null };
  const rest = [...argv];
  while (rest.length > 0) {
    const a = rest.shift();
    if (a === "--help" || a === "-h") args.command = "--help";
    else if (a === "--cdp") args.cdp = rest.shift();
    else if (a === "--out") args.out = rest.shift();
    else if (a === "--max-width") args.maxWidth = Number(rest.shift());
    else if (a === "--selector") args.selector = rest.shift();
    else if (a === "--viewports") args.viewports = rest.shift();
    else if (a.startsWith("--")) throw new Error(`unknown flag: ${a}`);
    else if (args.command === null) args.command = a;
    else args.positional.push(a);
  }
  args.cdp = args.cdp || DEFAULT_CDP;
  return args;
}

async function connect(cdpUrl) {
  const browser = await chromium.connectOverCDP(cdpUrl);
  let page = null;
  for (const ctx of browser.contexts()) {
    for (const p of ctx.pages()) {
      if (!page) page = p;
      // Prefer the main app page over about:blank / devtools.
      const url = p.url();
      if (url && !url.startsWith("about:") && !url.includes("devtools")) {
        page = p;
        break;
      }
    }
    if (page && page.url().includes("localhost")) break;
  }
  if (!page) {
    const ctx = browser.contexts()[0] || (await browser.newContext());
    page = await ctx.newPage();
  }
  return { browser, page };
}

async function loadRefs() {
  try {
    const { readFile } = await import("node:fs/promises");
    return JSON.parse(await readFile(REF_FILE, "utf8"));
  } catch {
    return {};
  }
}

async function saveRefs(refs) {
  await mkdir(path.dirname(REF_FILE), { recursive: true });
  await writeFile(REF_FILE, JSON.stringify(refs, null, 2), "utf8");
}

/** Build a compact YAML snapshot with deterministic refs and persist them. */
async function cmdSnapshot(page) {
  const data = await page.evaluate(() => {
    function accessibleName(el) {
      const aria = el.getAttribute("aria-label");
      if (aria) return aria.trim();
      const labelledBy = el.getAttribute("aria-labelledby");
      if (labelledBy) {
        const text = labelledBy
          .split(/\s+/)
          .map((id) => document.getElementById(id)?.textContent || "")
          .join(" ")
          .trim();
        if (text) return text;
      }
      if (el.labels && el.labels[0]) {
        const t = el.labels[0].textContent?.trim();
        if (t) return t;
      }
      const ph = el.getAttribute("placeholder");
      if (ph) return ph.trim();
      if (el.value && typeof el.value === "string" && el.value.trim()) return el.value.trim();
      const title = el.getAttribute("title");
      if (title) return title.trim();
      const text = (el.textContent || "").trim().replace(/\s+/g, " ");
      return text.length > 80 ? text.slice(0, 80) + "…" : text;
    }
    function roleOf(el) {
      const explicit = el.getAttribute("role");
      if (explicit) return explicit;
      const tag = el.tagName.toLowerCase();
      const map = {
        button: "button",
        a: "link",
        input: "textbox",
        textarea: "textbox",
        select: "combobox",
        h1: "heading", h2: "heading", h3: "heading",
        img: "img",
        main: "main", nav: "navigation", region: "region",
      };
      if (tag === "input") {
        const t = (el.getAttribute("type") || "").toLowerCase();
        if (t === "checkbox") return "checkbox";
        if (t === "radio") return "radio";
        if (t === "search") return "searchbox";
        if (t === "submit" || t === "button") return "button";
      }
      return map[tag] || null;
    }
    function visible(el) {
      const box = el.getBoundingClientRect();
      return box.width > 0 && box.height > 0;
    }
    function selectorFor(el) {
      const testid = el.getAttribute("data-testid");
      if (testid) return `[data-testid="${testid}"]`;
      if (el.id) return `#${el.id}`;
      return el.tagName.toLowerCase();
    }
    const targets = [];
    const interactive = Array.from(document.querySelectorAll("button, a, input, textarea, select, [role='button'], [role='textbox'], [role='combobox']"));
    for (const el of interactive) {
      if (!visible(el)) continue;
      const role = roleOf(el);
      if (!role) continue;
      targets.push({ el, role });
    }
    // Include landmark regions + headings for orientation (read-only).
    for (const sel of ["main", "nav", "header", "footer", "h1", "h2"]) {
      for (const el of document.querySelectorAll(sel)) {
        if (!visible(el)) continue;
        const role = roleOf(el) || "region";
        if (!targets.some((t) => t.el === el)) targets.push({ el, role });
      }
    }
    const refs = {};
    const lines = [];
    let pageTitle = document.title || "page";
    let w = window.innerWidth, h = window.innerHeight;
    lines.push(`page: ${JSON.stringify(`${pageTitle} (${w}x${h})`)}`);
    lines.push("refs:");
    targets.forEach((t, i) => {
      const ref = `e${i + 1}`;
      const name = accessibleName(t.el).replace(/"/g, "'");
      const focused = document.activeElement === t.el ? " [focused]" : "";
      const disabled = t.el.disabled || t.el.getAttribute("aria-disabled") === "true" ? " [disabled]" : "";
      lines.push(`  ${ref}: ${t.role} ${JSON.stringify(name)}${focused}${disabled}`);
      refs[ref] = { role: t.role, name, selector: selectorFor(t.el) };
    });
    return { lines, refs };
  });
  await saveRefs(data.refs);
  console.log(data.lines.join("\n"));
}

async function resolveRef(page, ref) {
  if (!/^e\d+$/.test(ref)) throw new Error(`invalid ref "${ref}" (expected e1, e2, ...)`);
  const refs = await loadRefs();
  const meta = refs[ref];
  if (!meta) throw new Error(`unknown ref "${ref}" — run \`node scripts/ui-qa.mjs snapshot\` first`);
  const loc = meta.selector.startsWith("[data-testid") || meta.selector.startsWith("#") || meta.selector.includes(">")
    ? page.locator(meta.selector)
    : page.locator(meta.selector);
  // Fall back to getByRole when the stored selector is a bare tag.
  if (meta.selector === meta.selector.toLowerCase() && !meta.selector.includes("[") && !meta.selector.includes("#")) {
    try {
      const roleCount = await page.getByRole(meta.role, { name: meta.name, exact: false }).count();
      if (roleCount > 0) return page.getByRole(meta.role, { name: meta.name, exact: false }).first();
    } catch { /* fall through */ }
  }
  return loc.first();
}

async function cmdClick(page, ref) {
  const loc = await resolveRef(page, ref);
  await loc.click({ timeout: 5000 });
  console.log(JSON.stringify({ ok: true, action: "click", ref }));
}

async function cmdFill(page, ref, text) {
  const loc = await resolveRef(page, ref);
  await loc.fill(text, { timeout: 5000 });
  console.log(JSON.stringify({ ok: true, action: "fill", ref }));
}

async function cmdPress(page, key) {
  await page.keyboard.press(key);
  console.log(JSON.stringify({ ok: true, action: "press", key }));
}

async function cmdLogs(page) {
  const logs = await page.evaluate(async () => {
    // Drain captured entries if the app instruments window.__qaLogs; otherwise
    // report what is observable now (empty — listeners attach per command).
    // To capture future output, attach listeners before acting.
    return { errors: [], warnings: [], uncaught: [] };
  });
  // Attach lightweight listeners and wait briefly so recent entries surface.
  const captured = await page.evaluate(async () => {
    const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
    const errors = [];
    const warnings = [];
    const uncaught = [];
    const onErr = (e) => { errors.push(String(e.message || e)); };
    const onWarn = (...a) => { warnings.push(a.join(" ")); };
    const onUncaught = (e) => { uncaught.push(String(e.message || e)); };
    window.addEventListener("error", onUncaught);
    window.addEventListener("unhandledrejection", (e) => { uncaught.push(String(e.reason?.message || e.reason || e)); });
    const origError = console.error;
    const origWarn = console.warn;
    console.error = (...a) => { errors.push(a.join(" ")); };
    console.warn = (...a) => { warnings.push(a.join(" ")); };
    await sleep(300);
    console.error = origError;
    console.warn = origWarn;
    window.removeEventListener("error", onUncaught);
    return { errors, warnings, uncaught };
  }).catch(() => ({ errors: [], warnings: [], uncaught: [] }));
  const report = { errors: [...(logs.errors || []), ...captured.errors], warnings: [...(logs.warnings || []), ...captured.warnings], uncaught: [...(logs.uncaught || []), ...captured.uncaught] };
  console.log(JSON.stringify(report, null, 2));
}

async function cmdViewport(page, w, h) {
  await page.setViewportSize({ width: Number(w), height: Number(h) });
  console.log(JSON.stringify({ ok: true, action: "viewport", width: Number(w), height: Number(h) }));
}

const AUDIT_SOURCE = () => {
  function isVisible(el, box) {
    const s = getComputedStyle(el);
    if (s.display === "none" || s.visibility === "hidden") return false;
    if (box.width === 0 || box.height === 0) return false;
    return true;
  }
  function luminance(r, g, b) {
    const f = (c) => { c /= 255; return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4); };
    return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
  }
  function parseColor(css) {
    if (!css || css === "transparent") return null;
    const m = css.match(/rgba?\(([^)]+)\)/);
    if (!m) return null;
    const parts = m[1].split(",").map((s) => parseFloat(s.trim()));
    if (parts.length === 4 && parts[3] === 0) return null;
    return { r: parts[0], g: parts[1], b: parts[2], a: parts.length === 4 ? parts[3] : 1 };
  }
  function effectiveBg(el) {
    let node = el;
    while (node && node !== document.body) {
      const bg = parseColor(getComputedStyle(node).backgroundColor);
      if (bg && bg.a > 0) return bg;
      node = node.parentElement;
    }
    return parseColor(getComputedStyle(document.body).backgroundColor) || { r: 255, g: 255, b: 255, a: 1 };
  }
  function contrast(fg, bg) {
    // Composite fg over bg when translucent.
    const a = fg.a ?? 1;
    const r = fg.r * a + bg.r * (1 - a);
    const g = fg.g * a + bg.g * (1 - a);
    const b = fg.b * a + bg.b * (1 - a);
    const l1 = luminance(r, g, b);
    const l2 = luminance(bg.r, bg.g, bg.b);
    const [hi, lo] = l1 > l2 ? [l1, l2] : [l2, l1];
    return (hi + 0.05) / (lo + 0.05);
  }
  function isScrollable(el) {
    const s = getComputedStyle(el);
    return /(auto|scroll)/.test(s.overflowX) || /(auto|scroll)/.test(s.overflowY) || /(auto|scroll)/.test(s.overflow);
  }
  function desc(el) {
    const tag = el.tagName.toLowerCase();
    const id = el.id ? `#${el.id}` : "";
    const cls = typeof el.className === "string" && el.className ? `.${el.className.split(/\s+/).slice(0, 2).join(".")}` : "";
    const label = el.getAttribute("aria-label") || el.getAttribute("placeholder") || (el.textContent || "").trim().slice(0, 40);
    return `${tag}${id}${cls} "${label}"`;
  }

  const issues = { overflow: [], overlap: [], media: [], contrast: [], targets: [], a11y: [], console: [] };

  const all = Array.from(document.querySelectorAll("body *")).slice(0, 800);
  const activeModal = document.querySelector('[aria-modal="true"]');
  const interactives = [];

  function isClippedByScrollAncestor(el, box) {
    let p = el.parentElement;
    while (p && p !== document.body) {
      const ps = getComputedStyle(p);
      if (/(auto|scroll|hidden)/.test(ps.overflowY) || /(auto|scroll|hidden)/.test(ps.overflow)) {
        const pb = p.getBoundingClientRect();
        if (box.bottom <= pb.top + 1 || box.top >= pb.bottom - 1) return true;
        if (box.top < pb.top && box.bottom > pb.top) return true; // partially scrolled out of top
      }
      p = p.parentElement;
    }
    return false;
  }

  for (const el of all) {
    if (el.closest('[data-decorative="ascii-backdrop"]')) continue;
    if (el.closest('[data-scaled-canvas="true"]')) continue;
    if (el.classList.contains("sr-only")) continue;
    if (el.closest(".katex-mathml")) continue;
    if (activeModal && !activeModal.contains(el)) continue;
    const box = el.getBoundingClientRect();
    if (!isVisible(el, box)) continue;

    // Overflow / clipping (ignore intentional single-line text-overflow: ellipsis)
    const st = getComputedStyle(el);
    const isEllipsis = st.textOverflow === "ellipsis" && st.whiteSpace === "nowrap" && st.overflowX === "hidden";
    const horizOverflow = !isEllipsis && el.scrollWidth > el.clientWidth + 2;
    const vertOverflow = el.scrollHeight > el.clientHeight + 2;
    if (!isScrollable(el) && (horizOverflow || vertOverflow)) {
      // Only flag text-bearing elements, not intentional containers.
      const text = (el.textContent || "").trim();
      if (text.length > 0 && el.children.length <= 3) {
        issues.overflow.push({ el: desc(el), scrollW: el.scrollWidth, clientW: el.clientWidth, scrollH: el.scrollHeight, clientH: el.clientHeight });
      }
    }

    // Broken media
    if (el.tagName === "IMG" && el.naturalWidth === 0) issues.media.push({ el: desc(el), kind: "img-naturalWidth-0" });
    if (el.tagName === "SVG" && (box.width === 0 || box.height === 0)) issues.media.push({ el: desc(el), kind: "svg-0x0" });
    if (el.tagName === "CANVAS" && box.width > 0 && box.height > 0) {
      try {
        const ctx = el.getContext("2d");
        if (ctx) {
          const d = ctx.getImageData(0, 0, Math.min(8, el.width), Math.min(8, el.height)).data;
          const blank = Array.from(d).every((v) => v === 0);
          if (blank) issues.media.push({ el: desc(el), kind: "canvas-blank" });
        }
      } catch { /* cross-origin canvas — skip */ }
    }

    // Target size + icon-button labels
    const role = el.getAttribute("role");
    const tag = el.tagName.toLowerCase();
    const isInteractive = ["button", "a", "input", "select", "textarea"].includes(tag) || role === "button";
    if (isInteractive) {
      if (box.width > 0 && box.height > 0 && (box.width < 28 || box.height < 28)) {
        issues.targets.push({ el: desc(el), w: Math.round(box.width), h: Math.round(box.height) });
      }
      const name = el.getAttribute("aria-label") || (el.textContent || "").trim();
      if (!name && !el.getAttribute("aria-labelledby")) {
        issues.a11y.push({ el: desc(el), kind: "missing-accessible-name" });
      }
      if (!isClippedByScrollAncestor(el, box)) {
        interactives.push({ el, box });
      }
    }

    // Contrast on direct text
    const ownText = Array.from(el.childNodes).some((n) => n.nodeType === Node.TEXT_NODE && n.textContent.trim().length > 0);
    if (ownText) {
      const fg = parseColor(getComputedStyle(el).color);
      if (fg) {
        const bg = effectiveBg(el);
        const ratio = contrast(fg, bg);
        const fontSize = parseFloat(getComputedStyle(el).fontSize) || 16;
        const weight = parseInt(getComputedStyle(el).fontWeight, 10) || 400;
        const large = fontSize >= 18 || (fontSize >= 14 && weight >= 700);
        const threshold = large ? 3.0 : 4.5;
        if (ratio < threshold) issues.contrast.push({ el: desc(el), ratio: Math.round(ratio * 100) / 100, threshold });
      }
    }
  }

  // Overlap between interactive boxes (ignore nesting).
  for (let i = 0; i < interactives.length; i++) {
    for (let j = i + 1; j < interactives.length; j++) {
      const a = interactives[i], b = interactives[j];
      if (a.el.contains(b.el) || b.el.contains(a.el)) continue;
      const x = Math.max(0, Math.min(a.box.right, b.box.right) - Math.max(a.box.left, b.box.left));
      const y = Math.max(0, Math.min(a.box.bottom, b.box.bottom) - Math.max(a.box.top, b.box.top));
      if (x > 2 && y > 2) issues.overlap.push({ a: desc(a.el), b: desc(b.el), overlapPx: `${Math.round(x)}x${Math.round(y)}` });
    }
  }

  const counts = {};
  for (const [k, v] of Object.entries(issues)) counts[k] = v.length;
  const total = Object.values(counts).reduce((s, n) => s + n, 0);
  return { issues, counts, total, viewport: `${window.innerWidth}x${window.innerHeight}` };
};

async function runAuditFor(page) {
  return page.evaluate(AUDIT_SOURCE);
}

async function cmdAudit(page, viewportsArg) {
  if (viewportsArg) {
    const list = viewportsArg.split(",").map((s) => s.trim()).filter(Boolean);
    const results = [];
    let totalIssues = 0;
    for (const vp of list) {
      const m = vp.match(/^(\d+)x(\d+)$/i);
      if (!m) throw new Error(`invalid viewport "${vp}" (expected WxH)`);
      await page.setViewportSize({ width: Number(m[1]), height: Number(m[2]) });
      await page.waitForTimeout(250);
      const r = await runAuditFor(page);
      r.viewportRequested = vp;
      results.push(r);
      totalIssues += r.total;
    }
    const report = { ok: totalIssues === 0, totalIssues, viewports: results };
    console.log(JSON.stringify(report, null, 2));
    process.exitCode = totalIssues === 0 ? 0 : 1;
  } else {
    const r = await runAuditFor(page);
    const report = { ok: r.total === 0, totalIssues: r.total, viewports: [r] };
    console.log(JSON.stringify(report, null, 2));
    process.exitCode = r.total === 0 ? 0 : 1;
  }
}

async function cmdScreenshot(page, out, maxWidth, selector) {
  if (!out) throw new Error("screenshot requires --out <path>");
  const absOut = path.isAbsolute(out) ? out : path.join(REPO_ROOT, out);
  await mkdir(path.dirname(absOut), { recursive: true });
  await page.setViewportSize({ width: Math.min(page.viewportSize()?.width || 1360, Number(maxWidth) || 1280), height: page.viewportSize()?.height || 860 });
  if (selector) {
    await page.locator(selector).first().screenshot({ path: absOut, type: "png" });
  } else {
    await page.screenshot({ path: absOut, type: "png", fullPage: false });
  }
  console.log(JSON.stringify({ ok: true, action: "screenshot", out: path.relative(REPO_ROOT, absOut) }));
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (!args.command || args.command === "--help") {
    printHelp();
    return;
  }

  const { browser, page } = await connect(args.cdp);
  const consoleErrors = [];
  page.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });
  page.on("pageerror", (err) => consoleErrors.push(String(err)));

  try {
    switch (args.command) {
      case "snapshot":
        await cmdSnapshot(page);
        break;
      case "click": {
        const ref = args.positional[0];
        if (!ref) throw new Error("click requires <ref>");
        await cmdClick(page, ref);
        break;
      }
      case "fill": {
        const [ref, ...rest] = args.positional;
        if (!ref || rest.length === 0) throw new Error("fill requires <ref> <text>");
        await cmdFill(page, ref, rest.join(" "));
        break;
      }
      case "press": {
        const key = args.positional[0];
        if (!key) throw new Error("press requires <key>");
        await cmdPress(page, key);
        break;
      }
      case "reload":
        await page.reload({ waitUntil: "networkidle" });
        console.log(JSON.stringify({ ok: true, action: "reload" }));
        break;
      case "logs":
        await cmdLogs(page);
        break;
      case "viewport": {
        const [w, h] = args.positional;
        if (!w || !h) throw new Error("viewport requires <width> <height>");
        await cmdViewport(page, w, h);
        break;
      }
      case "audit":
        await cmdAudit(page, args.viewports);
        break;
      case "screenshot":
        await cmdScreenshot(page, args.out, args.maxWidth, args.selector);
        break;
      default:
        printHelp();
        console.error(`unknown command: ${args.command}`);
        process.exitCode = 2;
    }
  } finally {
    await browser.close().catch(() => {});
  }
}

main().catch((err) => {
  console.error(JSON.stringify({ ok: false, error: String(err?.message || err) }));
  process.exit(1);
});
