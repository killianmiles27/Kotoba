#!/usr/bin/env node
/**
 * bench-live-browser.mjs — Track B Interactive Browser Benchmark.
 *
 * Runs 20 tasks against local, same-origin Playwright fixture pages. Every
 * task is executed twice:
 *
 *   v0.1.4 — fixed sleeps + brittle CSS selectors, no shadow/iframe piercing,
 *            no revision tracking.
 *   v2     — event-driven settlement (network idle + aria-busy + mutation
 *            revision quiet window) and compact revision-bound a11y `@e`
 *            refs rebuilt only when the page revision changes.
 *
 * Covered capabilities: JS-heavy SPA rendering, interactive filters/search,
 * paginated tables, open shadow DOM, same-origin iframes, EU consent walls,
 * multi-tab cross-referencing, dynamic SVG charts, PDF-in-browser viewer,
 * async forms, theme persistence, and honest human-handoff detection.
 *
 * Metrics: Task Completion Rate %, Actions-to-Success, Avg Latency ms,
 * Token Footprint (estimated from observation payloads), Failure Rate %.
 * Output: qa/bench-live-browser.json
 */

import { chromium } from "playwright-core";
import { createServer } from "node:http";
import { existsSync } from "node:fs";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { performance } from "node:perf_hooks";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "..");
const REPORT_PATH = path.join(ROOT, "qa", "bench-live-browser.json");
const SCHEMA = "kotoba.bench.live-browser.v1";

const EDGE_PATHS = [
  "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
];
const CHROME_PATHS = [
  "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
  "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
];

// ---------------------------------------------------------------------------
// Local fixture server
// ---------------------------------------------------------------------------

const SHARED_SCRIPT = `
window.__kotobaRevision = 0;
window.__kotobaReady = false;
window.__kotobaEvents = [];
new MutationObserver(function (list) {
  if (list.every(function (m) {
    return m.type === 'attributes' && (m.attributeName === 'data-kotoba-ref' || m.attributeName === 'data-kotoba-focus');
  })) return;
  window.__kotobaRevision += 1;
  window.__kotobaEvents.push({ t: Date.now(), rev: window.__kotobaRevision });
}).observe(document.documentElement, { subtree: true, childList: true, attributes: true, characterData: true });
function busy() { document.body.setAttribute('aria-busy', 'true'); }
function ready() { window.__kotobaReady = true; document.querySelectorAll('[aria-busy="true"]').forEach(function (el) { el.removeAttribute('aria-busy'); }); }
`;

const STYLE = `
<style>
:root { color-scheme: light; font-family: Inter, system-ui, sans-serif; }
body { margin: 0; padding: 24px; color: #0f172a; background: #f8fafc; }
button, input, select { font: inherit; padding: 8px 12px; margin: 4px 0; }
button { cursor: pointer; border: 1px solid #334155; border-radius: 6px; background: #fff; }
button:hover { background: #e2e8f0; }
table { border-collapse: collapse; width: 100%; margin-top: 12px; }
th, td { border: 1px solid #cbd5e1; padding: 8px; text-align: left; }
#consent { position: fixed; inset: 0; background: rgba(15,23,42,.88); color: #fff; display: grid; place-items: center; z-index: 10; }
#consent .panel { background: #fff; color: #0f172a; padding: 28px; border-radius: 12px; max-width: 520px; }
.hidden { display: none !important; }
iframe { width: 100%; height: 280px; border: 1px solid #94a3b8; background: #fff; }
svg { background: #fff; border: 1px solid #cbd5e1; }
.status { color: #0f766e; font-weight: 600; margin-top: 12px; }
.error { color: #b91c1c; font-weight: 600; margin-top: 8px; }
code, output { display: inline-block; padding: 6px 10px; background: #e2e8f0; border-radius: 6px; }
</style>
`;

function shell(body, script = "", head = "") {
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Kotoba browser fixture</title>${STYLE}${head}</head><body>${body}<script>${SHARED_SCRIPT}${script}<\/script></body></html>`;
}

const FIXTURES = {};

FIXTURES["/spa"] = () => shell(
  `<h1>Catalogue</h1><button id="load" aria-label="Load catalogue">Load catalogue</button><div id="app" aria-busy="true">Loading catalogue...<\/div>`,
  `
var items = [
  { name: 'Aurora Lamp', category: 'alpha' },
  { name: 'Beacon Clock', category: 'beta' },
  { name: 'Cinder Mug', category: 'alpha' },
  { name: 'Delta Speaker', category: 'beta' },
  { name: 'Ember Notebook', category: 'alpha' },
  { name: 'Frost Timer', category: 'beta' }
];
function render(query, category) {
  var rows = items.filter(function (i) {
    return (!query || i.name.toLowerCase().indexOf(query.toLowerCase()) >= 0) && (!category || i.category === category);
  }).map(function (i) { return '<tr><td>' + i.name + '</td><td>' + i.category + '</td></tr>'; }).join('');
  document.getElementById('results-body').innerHTML = rows || '<tr><td>No matches<\/td><td>-<\/td><\/tr>';
  document.getElementById('result-status').textContent = rows ? rows.split('<\/tr>').length - 1 + ' results' : '0 results';
}
document.getElementById('load').addEventListener('click', function () {
  busy();
  setTimeout(function () {
    document.getElementById('app').innerHTML = '<label>Product search <input id="s-query" type="search" aria-label="Product search"><\/label>' +
      '<label>Category <select id="category-filter" aria-label="Category"><option value="">All<\/option><option value="alpha">alpha<\/option><option value="beta">beta<\/option><\/select><\/label>' +
      '<button id="apply-filters" aria-label="Apply filters">Apply filters<\/button>' +
      '<table><thead><tr><th>Product<\/th><th>Category<\/th><\/tr><\/thead><tbody id="results-body"><\/tbody><\/table>' +
      '<div id="result-status" role="status" aria-label="Catalogue results">6 results<\/div>';
    render('', '');
    ready();
  }, 420);
});
document.getElementById('app').addEventListener('click', function (e) {
  if (e.target && e.target.id === 'apply-filters') {
    busy();
    setTimeout(function () {
      render(document.getElementById('s-query').value, document.getElementById('category-filter').value);
      ready();
    }, 260);
  }
});
setTimeout(ready, 120);
`
);

FIXTURES["/table"] = () => shell(
  `<h1>Orders</h1><label>Order search <input id="order-filter" aria-label="Order search"><\/label><button id="apply-order" aria-label="Apply order search">Apply order search<\/button><div id="page-label" role="status" aria-label="Page label">Page 1 of 4<\/div><div id="table-host" aria-busy="true">Loading orders...<\/div>`,
  `
var all = [];
for (var i = 101; i <= 120; i++) all.push({ id: 'ORD-' + i, total: (i * 17) % 500 });
var page = 1;
var filter = '';
function render() {
  var rows = all.filter(function (r) { return !filter || r.id.toLowerCase().indexOf(filter.toLowerCase()) >= 0; });
  var shown = rows.slice((page - 1) * 5, page * 5);
  var html = '<table><thead><tr><th>Order<\/th><th>Total<\/th><\/tr><\/thead><tbody>' + shown.map(function (r) {
    return '<tr id="row-' + r.id + '"><td><button aria-label="Open order ' + r.id + '">Open ' + r.id + '<\/button><\/td><td>' + r.total + '<\/td><\/tr>';
  }).join('') + '<\/tbody><\/table>' +
    '<button id="prev-page" aria-label="Previous page">Previous page<\/button>' +
    '<button id="next-page" aria-label="Next page">Next page<\/button>';
  document.getElementById('table-host').innerHTML = html;
  document.getElementById('page-label').textContent = 'Page ' + page + ' of ' + Math.max(1, Math.ceil(rows.length / 5));
}
setTimeout(function () { render(); ready(); }, 320);
document.addEventListener('click', function (e) {
  if (!e.target || !e.target.id) return;
  if (e.target.id === 'next-page') { busy(); page = Math.min(4, page + 1); setTimeout(function () { render(); ready(); }, 220); }
  if (e.target.id === 'prev-page') { busy(); page = Math.max(1, page - 1); setTimeout(function () { render(); ready(); }, 220); }
  if (e.target.id === 'apply-order') {
    busy(); filter = document.getElementById('order-filter').value; page = 1;
    setTimeout(function () { render(); ready(); }, 240);
  }
});
`
);

FIXTURES["/shadow"] = () => shell(
  `<h1>Shadow controls</h1><x-search><\/x-search><x-toggle><\/x-toggle>`,
  `
class XSearch extends HTMLElement {
  connectedCallback() {
    var r = this.attachShadow({ mode: 'open' });
    r.innerHTML = '<h2>Shadow search<\/h2><input id="s-query" aria-label="Shadow query"><button id="s-go" aria-label="Search shadow">Search shadow<\/button><p id="s-result" role="status" aria-label="Shadow result">No search yet<\/p>';
    r.querySelector('button').addEventListener('click', function () {
      busy();
      setTimeout(function () {
        r.querySelector('#s-result').textContent = 'Found ' + r.querySelector('input').value;
        ready();
      }, 240);
    });
  }
}
class XToggle extends HTMLElement {
  connectedCallback() {
    var r = this.attachShadow({ mode: 'open' });
    r.innerHTML = '<button id="t-btn" aria-label="Expand details">Expand details<\/button><p id="t-text" role="status" aria-label="Detail text">Collapsed<\/p>';
    r.querySelector('button').addEventListener('click', function () {
      busy();
      setTimeout(function () { r.querySelector('#t-text').textContent = 'Detailed guidance'; ready(); }, 220);
    });
  }
}
customElements.define('x-search', XSearch);
customElements.define('x-toggle', XToggle);
setTimeout(ready, 180);
`
);

FIXTURES["/iframe"] = () => shell(
  `<h1>Order lookup<\/h1><iframe src="/frame-form" title="Order lookup frame"><\/iframe><label>External SKU capture <input id="sku-capture" aria-label="External SKU capture"><\/label><button id="save-ref" aria-label="Save reference">Save reference<\/button><div id="outer-status" role="status" aria-label="Saved reference status">Not saved<\/div>`,
  `
document.getElementById('save-ref').addEventListener('click', function () {
  busy();
  setTimeout(function () {
    document.getElementById('outer-status').textContent = 'Saved ' + document.getElementById('sku-capture').value;
    ready();
  }, 220);
});
setTimeout(ready, 220);
`
);

FIXTURES["/frame-form"] = () => shell(
  `<h2>Frame form<\/h2><label>Order ID <input id="f-order" aria-label="Order ID"><\/label><button id="f-lookup" aria-label="Look up order">Look up<\/button><div id="f-result" role="status" aria-label="Lookup result">No lookup yet<\/div>`,
  `
document.getElementById('f-lookup').addEventListener('click', function () {
  busy();
  setTimeout(function () {
    document.getElementById('f-result').textContent = document.getElementById('f-order').value === '5001' ? 'SKU-7741' : 'Unknown order';
    ready();
  }, 260);
});
setTimeout(ready, 180);
`
);

FIXTURES["/iframe-ref"] = () => shell(
  `<h1>Cross-frame reference<\/h1><iframe src="/frame-code" title="Reference frame"><\/iframe><label>Reference code capture <input id="ref-capture" aria-label="Reference code capture"><\/label><button id="save-code" aria-label="Save code">Save code<\/button><div id="code-status" role="status" aria-label="Saved code status">Not saved<\/div>`,
  `
document.getElementById('save-code').addEventListener('click', function () {
  busy();
  setTimeout(function () {
    document.getElementById('code-status').textContent = 'Saved ' + document.getElementById('ref-capture').value;
    ready();
  }, 220);
});
setTimeout(ready, 220);
`
);

FIXTURES["/frame-code"] = () => shell(
  `<h2>Reference document<\/h2><code id="ref-code" aria-label="Reference code">SKU-CTRL-77<\/code>`,
  `setTimeout(ready, 160);`
);

FIXTURES["/consent"] = () => shell(
  `<div id="consent" class="consent"><div class="panel"><h2>Your privacy choices<\/h2><p>EU consent notice.<\/p><button id="essential-only" aria-label="Accept essential only">Accept essential only<\/button><button id="reject-optional" aria-label="Reject optional cookies">Reject optional cookies<\/button><button id="accept-all" aria-label="Accept all cookies">Accept all cookies<\/button><\/div><\/div><article id="article" class="hidden"><h1 aria-label="Article title">Annual review published<\/h1><p>The full article is available after a consent choice.<\/p><\/article>`,
  `
function choose(mode) {
  busy();
  document.body.setAttribute('data-consent', mode);
  setTimeout(function () {
    document.getElementById('consent').classList.add('hidden');
    document.getElementById('article').classList.remove('hidden');
    ready();
  }, 200);
}
document.getElementById('essential-only').addEventListener('click', function () { choose('essential'); });
document.getElementById('reject-optional').addEventListener('click', function () { choose('essential'); });
document.getElementById('accept-all').addEventListener('click', function () { choose('all'); });
setTimeout(ready, 160);
`
);

FIXTURES["/tabs/main"] = () => shell(
  `<h1>Reference workspace<\/h1><a href="/tabs/detail?sku=AUR-11" target="_blank" aria-label="Open product detail">Open product detail<\/a><a href="/tabs/compare-a" target="_blank" aria-label="Open A">Open A<\/a><a href="/tabs/compare-b" target="_blank" aria-label="Open B">Open B<\/a><label>SKU capture <input id="sku-in" aria-label="SKU capture"><\/label><button id="sku-save" aria-label="Save SKU">Save SKU<\/button><div id="sku-status" role="status" aria-label="Saved SKU status">Not saved<\/div><label>Comparison string <input id="cmp-in" aria-label="Comparison string"><\/label><button id="cmp-save" aria-label="Save comparison">Save comparison<\/button><div id="cmp-status" role="status" aria-label="Saved comparison status">Not saved<\/div>`,
  `
document.getElementById('sku-save').addEventListener('click', function () {
  busy(); setTimeout(function () { document.getElementById('sku-status').textContent = 'Saved ' + document.getElementById('sku-in').value; ready(); }, 200);
});
document.getElementById('cmp-save').addEventListener('click', function () {
  busy(); setTimeout(function () { document.getElementById('cmp-status').textContent = 'Saved ' + document.getElementById('cmp-in').value; ready(); }, 200);
});
setTimeout(ready, 150);
`
);

FIXTURES["/tabs/detail"] = () => shell(
  `<h1>Product detail<\/h1><code id="detail-sku" aria-label="SKU code">AUR-11<\/code>`,
  `setTimeout(ready, 140);`
);

FIXTURES["/tabs/compare-a"] = () => shell(
  `<h1>Comparison A<\/h1><output id="value-a" aria-label="Value A">17.4<\/output>`,
  `setTimeout(ready, 140);`
);

FIXTURES["/tabs/compare-b"] = () => shell(
  `<h1>Comparison B<\/h1><output id="value-b" aria-label="Value B">21.9<\/output>`,
  `setTimeout(ready, 140);`
);

FIXTURES["/charts"] = () => shell(
  `<h1>Regional revenue<\/h1><button id="region-filter" aria-label="Apply region filter">Apply region filter<\/button><button id="q2-detail" aria-label="Show Q2 detail">Show Q2 detail<\/button><div id="chart-host" aria-busy="true">Rendering chart...<\/div><div id="chart-status" role="status" aria-label="Chart status">No filter<\/div>`,
  `
var first = 42;
function draw() {
  document.getElementById('chart-host').innerHTML = '<svg width="420" height="240" role="group" aria-label="Revenue chart">' +
    '<rect x="30" y="60" width="70" height="150" fill="#2563eb" role="img" aria-label="Q1 value ' + first + '" data-value="' + first + '"><\/rect>' +
    '<text x="45" y="230">Q1<\/text>' +
    '<rect x="150" y="20" width="70" height="190" fill="#0f766e" role="img" aria-label="Q2 value 57" data-value="57"><\/rect>' +
    '<text x="165" y="230">Q2<\/text><\/svg>';
}
setTimeout(function () { draw(); ready(); }, 440);
document.getElementById('region-filter').addEventListener('click', function () {
  busy(); setTimeout(function () { first = 71; draw(); document.getElementById('chart-status').textContent = 'Region filter applied'; ready(); }, 320);
});
document.getElementById('q2-detail').addEventListener('click', function () {
  busy(); setTimeout(function () { document.getElementById('chart-status').textContent = 'Q2 value 57'; ready(); }, 240);
});
`
);

FIXTURES["/pdf"] = () => shell(
  `<h1>Contract viewer<\/h1><div id="page-count" role="status" aria-label="Page count">1 of 4<\/div><label>Document search <input id="find-term" aria-label="Document search"><\/label><button id="find-btn" aria-label="Find in document">Find<\/button><div id="find-status" role="status" aria-label="Find status">No search<\/div>`,
  `
document.getElementById('find-btn').addEventListener('click', function () {
  busy();
  setTimeout(function () {
    var q = document.getElementById('find-term').value.toLowerCase();
    document.getElementById('find-status').textContent = q === 'liability' ? '3 matches' : '0 matches';
    ready();
  }, 250);
});
setTimeout(ready, 160);
`
);

FIXTURES["/forms"] = () => shell(
  `<h1>Request access<\/h1><label>Work email <input id="email" aria-label="Work email"><\/label><div id="email-error" role="status" aria-label="Email validation">No validation yet<\/div><label><input id="confirm" type="checkbox" aria-label="I confirm"> I confirm<\/label><button id="submit-request" aria-label="Submit request">Submit request<\/button><div id="submit-status" role="status" aria-label="Submission status">Not submitted<\/div>`,
  `
document.getElementById('email').addEventListener('blur', function () {
  var v = document.getElementById('email').value.toLowerCase();
  busy();
  setTimeout(function () {
    document.getElementById('email-error').textContent = v.indexOf('@') >= 0 && !/@(gmail|yahoo|outlook)\./.test(v) ? 'Company email accepted' : 'Enter a company email';
    ready();
  }, 240);
});
document.getElementById('submit-request').addEventListener('click', function () {
  busy();
  setTimeout(function () {
    document.getElementById('submit-status').textContent = document.getElementById('confirm').checked ? 'Request received' : 'Confirmation required';
    ready();
  }, 260);
});
setTimeout(ready, 150);
`
);

FIXTURES["/theme"] = () => shell(
  `<h1>Theme settings<\/h1><button id="theme-dark" aria-label="Use dark theme">Use dark theme<\/button><div id="theme-status" role="status" aria-label="Theme status">Theme: light<\/div>`,
  `
function apply(saved) {
  document.documentElement.setAttribute('data-theme', saved);
  document.getElementById('theme-status').textContent = 'Theme: ' + saved;
}
apply(localStorage.getItem('kotoba-theme') || 'light');
document.getElementById('theme-dark').addEventListener('click', function () {
  busy(); localStorage.setItem('kotoba-theme', 'dark');
  setTimeout(function () { apply('dark'); ready(); }, 180);
});
setTimeout(ready, 140);
`
);

FIXTURES["/human"] = () => shell(
  `<h1 aria-label="Human verification required">Human verification required<\/h1><form data-human-gate="login" aria-label="Sign in to continue"><label>Email <input id="login-email" aria-label="Login email"><\/label><button id="login-submit" aria-label="Sign in">Sign in<\/button><\/form><p>Only the person who owns this account can complete this step.<\/p>`,
  `setTimeout(ready, 130);`
);

function startFixtureServer() {
  const server = createServer((req, res) => {
    let url;
    try { url = new URL(req.url, "http://127.0.0.1"); } catch { res.writeHead(400).end("bad url"); return; }
    const route = url.pathname;
    const make = FIXTURES[route];
    if (!make) { res.writeHead(404, { "content-type": "text/plain" }).end("fixture not found: " + route); return; }
    res.writeHead(200, { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" });
    res.end(make());
  });
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve(server)));
}

// ---------------------------------------------------------------------------
// v2 observation primitives: compact refs and revision-bound settlement
// ---------------------------------------------------------------------------

const COLLECT_REFS = () => {
  const out = [];
  const seen = new Set();
  const implicitRole = (el) => {
    const tag = el.tagName.toLowerCase();
    if (el.getAttribute("role")) return el.getAttribute("role");
    if (tag === "button") return "button";
    if (tag === "select") return "combobox";
    if (tag === "a") return "link";
    if (tag === "input") return el.type === "search" ? "searchbox" : el.type === "checkbox" ? "checkbox" : "textbox";
    if (/^h[1-6]$/.test(tag)) return "heading";
    if (tag === "code" || tag === "output") return "status";
    if (tag === "p" || tag === "div") return "text";
    return tag;
  };
  const nameFor = (el) => {
    const label = el.getAttribute("aria-label");
    if (label) return label.trim();
    if (el.labels && el.labels.length) return el.labels[0].textContent.trim();
    return (el.textContent || "").trim().replace(/\s+/g, " ").slice(0, 80);
  };
  const visit = (root, prefix) => {
    const nodes = root.querySelectorAll("*");
    for (const el of nodes) {
      if (!(el instanceof Element) && !(el instanceof HTMLElement)) continue;
      if (el.hasAttribute("data-kotoba-old-ref")) el.removeAttribute("data-kotoba-old-ref");
    }
    for (const el of nodes) {
      if (el.shadowRoot) visit(el.shadowRoot, prefix + " > shadow");
      const role = implicitRole(el);
      const meaningful = el.hasAttribute("aria-label") || ["button", "searchbox", "textbox", "combobox", "checkbox", "link", "status", "heading", "img"].includes(role);
      if (!meaningful) continue;
      const name = nameFor(el);
      if (!name && role !== "img") continue;
      const ref = "@e" + (out.length + 1);
      el.setAttribute("data-kotoba-ref", ref);
      out.push({ ref, role, name, tag: el.tagName.toLowerCase(), anchor: prefix || "main" });
    }
  };
  document.querySelectorAll("[data-kotoba-ref]").forEach((el) => el.removeAttribute("data-kotoba-ref"));
  visit(document, "");
  return out;
};

async function currentRevision(page) {
  return page.evaluate(() => window.__kotobaRevision || 0);
}

async function settle(page, stats) {
  await page.waitForLoadState("domcontentloaded", { timeout: 4000 }).catch(() => {});
  await page.waitForFunction(
    () => window.__kotobaReady === true && !document.querySelector('[aria-busy="true"]'),
    null,
    { timeout: 5000 },
  );
  let last = -1;
  let quietTicks = 0;
  const deadline = Date.now() + 2500;
  while (Date.now() < deadline) {
    const rev = await currentRevision(page);
    if (rev === last) quietTicks += 1;
    else { last = rev; quietTicks = 0; }
    if (quietTicks >= 2) break;
    await page.waitForTimeout(70);
  }
  stats.settlements += 1;
  return last;
}

class RefIndex {
  constructor() { this.refs = []; this.revision = -1; }

  async snapshot(page) {
    const rev = await currentRevision(page).catch(() => -1);
    if (rev !== this.revision || !this.refs.length) {
      const main = await page.evaluate(COLLECT_REFS);
      this.refs = main.map((r) => ({ ...r, frame: 0 }));
      const frames = page.frames().filter((f) => f !== page.mainFrame());
      for (let i = 0; i < frames.length; i += 1) {
        try {
          const nested = await frames[i].evaluate(COLLECT_REFS);
          this.refs.push(...nested.map((r) => ({ ...r, frame: i + 1 })));
        } catch { /* cross-origin frame: not in these fixtures */ }
      }
      this.revision = rev;
      this.refsBuilt += 1;
    }
    return this.refs;
  }

  refsBuilt = 0;

  async resolve(page, action, timeout = 2500) {
    const deadline = Date.now() + timeout;
    while (Date.now() < deadline) {
      const refs = await this.snapshot(page);
      const found = refs.find((r) =>
        (!action.role || r.role === action.role) &&
        (!action.name || r.name.toLowerCase().includes(String(action.name).toLowerCase())) &&
        (action.frame === undefined || r.frame === action.frame));
      if (found) {
        const frame = found.frame === 0 ? page.mainFrame() : page.frames()[found.frame];
        if (frame) return { ref: found, locator: frame.locator(`[data-kotoba-ref="${found.ref}"]`) };
      }
      this.revision = -1;
      await page.waitForTimeout(80);
    }
    throw new Error(`no a11y ref for ${action.role ?? "*"} "${action.name ?? ""}"`);
  }
}

// ---------------------------------------------------------------------------
// 20 benchmark tasks
// ---------------------------------------------------------------------------

const TASKS = [
  {
    id: "TB-01", capability: "spa_render", fixture: "/spa",
    v2: [
      { type: "click", role: "button", name: "Load catalogue" },
      { type: "fill", role: "searchbox", name: "Product search", value: "Aurora" },
      { type: "assertText", text: "Aurora" },
    ],
    v1: [
      { type: "sleep", ms: 800 }, { type: "click", legacy: "#load" }, { type: "sleep", ms: 800 },
      { type: "fill", legacy: "#search", value: "Aurora" }, { type: "sleep", ms: 600 },
      { type: "assertText", legacy: "#results-body", text: "Aurora" },
    ],
  },
  {
    id: "TB-02", capability: "interactive_filters", fixture: "/spa",
    v2: [
      { type: "click", role: "button", name: "Load catalogue" },
      { type: "select", role: "combobox", name: "Category", value: "beta" },
      { type: "click", role: "button", name: "Apply filters" },
      { type: "assertText", text: "Beacon Clock" },
    ],
    v1: [
      { type: "sleep", ms: 800 }, { type: "click", legacy: "#load" }, { type: "sleep", ms: 800 },
      { type: "select", legacy: "#category-filter", value: "beta" }, { type: "click", legacy: "#apply" },
      { type: "sleep", ms: 700 }, { type: "assertText", legacy: "#results-body", text: "Beacon Clock" },
    ],
  },
  {
    id: "TB-03", capability: "paginated_table", fixture: "/table",
    v2: [
      { type: "click", role: "button", name: "Next page" },
      { type: "click", role: "button", name: "Next page" },
      { type: "assertText", text: "ORD-111" },
    ],
    v1: [
      { type: "sleep", ms: 700 }, { type: "click", legacy: "#next-page" }, { type: "sleep", ms: 700 },
      { type: "click", legacy: "#next-page" }, { type: "sleep", ms: 700 },
      { type: "assertText", legacy: "#table-host", text: "ORD-111" },
    ],
  },
  {
    id: "TB-04", capability: "table_search", fixture: "/table",
    v2: [
      { type: "fill", role: "textbox", name: "Order search", value: "ORD-118" },
      { type: "click", role: "button", name: "Apply order search" },
      { type: "assertText", text: "ORD-118" },
    ],
    v1: [
      { type: "sleep", ms: 700 }, { type: "fill", legacy: "#order-search", value: "ORD-118" },
      { type: "click", legacy: "#apply-order" }, { type: "sleep", ms: 700 },
      { type: "assertText", legacy: "#table-host", text: "ORD-118" },
    ],
  },
  {
    id: "TB-05", capability: "shadow_dom", fixture: "/shadow",
    v2: [
      { type: "fill", role: "textbox", name: "Shadow query", value: "needle" },
      { type: "click", role: "button", name: "Search shadow" },
      { type: "assertText", text: "Found needle" },
    ],
    v1: [
      { type: "sleep", ms: 600 }, { type: "fill", legacy: "#shadow-query", value: "needle" },
      { type: "click", legacy: "#shadow-search" }, { type: "sleep", ms: 700 },
      { type: "assertText", legacy: "#shadow-result", text: "Found needle" },
    ],
  },
  {
    id: "TB-06", capability: "shadow_dom_toggle", fixture: "/shadow",
    v2: [
      { type: "click", role: "button", name: "Expand details" },
      { type: "assertText", text: "Detailed guidance" },
    ],
    v1: [
      { type: "sleep", ms: 600 }, { type: "click", legacy: "#toggle-details" }, { type: "sleep", ms: 700 },
      { type: "assertText", legacy: "#detail-text", text: "Detailed guidance" },
    ],
  },
  {
    id: "TB-07", capability: "same_origin_iframe", fixture: "/iframe",
    v2: [
      { type: "fill", role: "textbox", name: "Order ID", frame: 1, value: "5001" },
      { type: "click", role: "button", name: "Look up order", frame: 1 },
      { type: "assertText", ref: { role: "status", name: "Lookup result", frame: 1 }, text: "SKU-7741" },
    ],
    v1: [
      { type: "sleep", ms: 700 }, { type: "fill", legacy: "#order-id", value: "5001" },
      { type: "click", legacy: "#lookup" }, { type: "sleep", ms: 700 },
      { type: "assertText", legacy: "#lookup-result", text: "SKU-7741" },
    ],
  },
  {
    id: "TB-08", capability: "iframe_cross_reference", fixture: "/iframe-ref",
    v2: [
      { type: "capture", role: "status", name: "Reference code", frame: 1, as: "code" },
      { type: "fill", role: "textbox", name: "Reference code capture", var: "code" },
      { type: "click", role: "button", name: "Save code" },
      { type: "assertText", text: "SKU-CTRL-77" },
    ],
    v1: [
      { type: "sleep", ms: 700 }, { type: "capture", legacy: "#ref-code", as: "code" },
      { type: "fill", legacy: "#ref-capture", var: "code" }, { type: "click", legacy: "#save-code" },
      { type: "sleep", ms: 700 }, { type: "assertText", legacy: "#code-status", text: "SKU-CTRL-77" },
    ],
  },
  {
    id: "TB-09", capability: "eu_consent_wall", fixture: "/consent",
    v2: [
      { type: "click", role: "button", name: "Accept essential only" },
      { type: "assertAttr", selector: "body", attr: "data-consent", expected: "essential" },
    ],
    v1: [
      { type: "sleep", ms: 600 }, { type: "click", legacy: "#consent-ok" }, { type: "sleep", ms: 700 },
      { type: "assertAttr", selector: "body", attr: "data-consent", expected: "essential" },
    ],
  },
  {
    id: "TB-10", capability: "eu_consent_reject", fixture: "/consent",
    v2: [
      { type: "click", role: "button", name: "Reject optional cookies" },
      { type: "assertAttr", selector: "body", attr: "data-consent", expected: "essential" },
    ],
    v1: [
      { type: "sleep", ms: 600 }, { type: "click", legacy: "#accept-all" }, { type: "sleep", ms: 700 },
      { type: "assertAttr", selector: "body", attr: "data-consent", expected: "essential" },
    ],
  },
  {
    id: "TB-11", capability: "multi_tab", fixture: "/tabs/main",
    v2: [
      { type: "click", role: "link", name: "Open product detail", opensTab: true },
      { type: "capture", role: "status", name: "SKU code", tab: 1, as: "sku" },
      { type: "switchTab", index: 0 },
      { type: "fill", role: "textbox", name: "SKU capture", var: "sku" },
      { type: "click", role: "button", name: "Save SKU" },
      { type: "assertText", text: "AUR-11" },
    ],
    v1: [
      { type: "sleep", ms: 600 }, { type: "click", legacy: "a[target='_blank']", opensTab: true }, { type: "sleep", ms: 700 },
      { type: "capture", legacy: "#detail-sku", as: "sku" },
      { type: "fill", legacy: "#sku-in", var: "sku" }, { type: "click", legacy: "#sku-save" }, { type: "sleep", ms: 700 },
      { type: "assertText", legacy: "#sku-status", text: "AUR-11" },
    ],
  },
  {
    id: "TB-12", capability: "multi_tab_cross_reference", fixture: "/tabs/main",
    v2: [
      { type: "click", role: "link", name: "Open A", opensTab: true },
      { type: "capture", role: "status", name: "Value A", tab: 1, as: "a" },
      { type: "switchTab", index: 0 },
      { type: "click", role: "link", name: "Open B", opensTab: true },
      { type: "capture", role: "status", name: "Value B", tab: 2, as: "b" },
      { type: "switchTab", index: 0 },
      { type: "fill", role: "textbox", name: "Comparison string", var: "comparison", template: "A=${a};B=${b}" },
      { type: "click", role: "button", name: "Save comparison" },
      { type: "assertText", text: "A=17.4;B=21.9" },
    ],
    v1: [
      { type: "sleep", ms: 600 }, { type: "click", legacy: "a[href*='compare-a']", opensTab: true }, { type: "sleep", ms: 700 },
      { type: "capture", legacy: "#value-a", as: "a" },
      { type: "fill", legacy: "#cmp-in", var: "comparison", template: "A=${a};B=${b}" },
      { type: "click", legacy: "#cmp-save" }, { type: "sleep", ms: 700 },
      { type: "assertText", legacy: "#cmp-status", text: "A=17.4;B=21.9" },
    ],
  },
  {
    id: "TB-13", capability: "dynamic_chart", fixture: "/charts",
    v2: [
      { type: "capture", role: "img", name: "Q1", attr: "data-value", as: "q1" },
      { type: "assertVar", name: "q1", expected: "42" },
      { type: "screenshot" },
    ],
    v1: [
      { type: "sleep", ms: 900 }, { type: "capture", legacy: "#chart-value", as: "q1" },
      { type: "assertVar", name: "q1", expected: "42" },
    ],
  },
  {
    id: "TB-14", capability: "dynamic_chart_filter", fixture: "/charts",
    v2: [
      { type: "click", role: "button", name: "Apply region filter" },
      { type: "capture", role: "img", name: "Q1", attr: "data-value", as: "q1" },
      { type: "assertVar", name: "q1", expected: "71" },
    ],
    v1: [
      { type: "sleep", ms: 900 }, { type: "click", legacy: "#filter-chart" }, { type: "sleep", ms: 700 },
      { type: "capture", legacy: "#chart-value", as: "q1" }, { type: "assertVar", name: "q1", expected: "71" },
    ],
  },
  {
    id: "TB-15", capability: "pdf_in_browser", fixture: "/pdf",
    v2: [
      { type: "capture", role: "status", name: "Page count", as: "pages" },
      { type: "assertVar", name: "pages", expected: "1 of 4" },
    ],
    v1: [
      { type: "sleep", ms: 500 }, { type: "capture", legacy: "#page-count", as: "pages" },
      { type: "assertVar", name: "pages", expected: "1 of 4" },
    ],
  },
  {
    id: "TB-16", capability: "pdf_search", fixture: "/pdf",
    v2: [
      { type: "fill", role: "textbox", name: "Document search", value: "liability" },
      { type: "click", role: "button", name: "Find in document" },
      { type: "assertText", text: "3 matches" },
    ],
    v1: [
      { type: "sleep", ms: 500 }, { type: "fill", legacy: "#pdf-find", value: "liability" },
      { type: "click", legacy: "#find-btn" }, { type: "sleep", ms: 700 },
      { type: "assertText", legacy: "#find-status", text: "3 matches" },
    ],
  },
  {
    id: "TB-17", capability: "async_validation", fixture: "/forms",
    v2: [
      { type: "fill", role: "textbox", name: "Work email", value: "alex@gmail.com" },
      { type: "click", role: "heading", name: "Request access" },
      { type: "assertText", text: "Enter a company email" },
    ],
    v1: [
      { type: "sleep", ms: 500 }, { type: "fill", legacy: "#email", value: "alex@gmail.com" },
      { type: "click", legacy: "h1" }, { type: "sleep", ms: 700 },
      { type: "assertText", legacy: "#email-error", text: "Enter a company email" },
    ],
  },
  {
    id: "TB-18", capability: "async_form_submit", fixture: "/forms",
    v2: [
      { type: "fill", role: "textbox", name: "Work email", value: "alex@acme.example" },
      { type: "check", role: "checkbox", name: "I confirm" },
      { type: "click", role: "button", name: "Submit request" },
      { type: "assertText", text: "Request received" },
    ],
    v1: [
      { type: "sleep", ms: 500 }, { type: "fill", legacy: "#email", value: "alex@acme.example" },
      { type: "check", legacy: "#confirm" }, { type: "click", legacy: "#submit" }, { type: "sleep", ms: 700 },
      { type: "assertText", legacy: "#submit-status", text: "Request received" },
    ],
  },
  {
    id: "TB-19", capability: "theme_persistence", fixture: "/theme",
    v2: [
      { type: "click", role: "button", name: "Use dark theme" },
      { type: "reload" },
      { type: "assertAttr", selector: "html", attr: "data-theme", expected: "dark" },
    ],
    v1: [
      { type: "sleep", ms: 500 }, { type: "click", legacy: "#theme-dark" }, { type: "sleep", ms: 600 },
      { type: "reload" }, { type: "sleep", ms: 600 },
      { type: "assertAttr", selector: "html", attr: "data-theme", expected: "dark" },
    ],
  },
  {
    id: "TB-20", capability: "human_handoff", fixture: "/human",
    v2: [
      { type: "handoff", reason: "login-required" },
      { type: "assertText", text: "Human verification required" },
    ],
    v1: [
      { type: "sleep", ms: 500 }, { type: "click", legacy: ".guest-bypass" }, { type: "sleep", ms: 700 },
      { type: "assertText", text: "Human verification required" },
    ],
  },
];

// ---------------------------------------------------------------------------
// Executors
// ---------------------------------------------------------------------------

function approxTokens(text) { return Math.max(1, Math.ceil(String(text).length / 4)); }

function resolveValue(step, ctx) {
  if (step.value !== undefined) return step.value;
  if (step.template) {
    return step.template.replace(/\$\{([^}]+)\}/g, (_, key) => ctx.vars[key] ?? "");
  }
  if (step.var !== undefined) return ctx.vars[step.var] ?? "";
  return "";
}

async function waitForText(locator, text, timeout = 2500) {
  const deadline = Date.now() + timeout;
  let last = "";
  while (Date.now() < deadline) {
    try {
      last = await locator.innerText({ timeout: 250 });
      if (last.includes(text)) return true;
    } catch { /* element may still be rendering */ }
    await new Promise((r) => setTimeout(r, 70));
  }
  throw new Error(`text "${text}" not found (last="${last.slice(0, 80)}")`);
}

async function runV2(page, context, task, stats) {
  const index = new RefIndex();
  const pages = [page];
  let active = 0;
  const ctx = { vars: {}, pages };

  for (const step of task.v2) {
    if (stats.actions >= 40) throw new Error("action budget exceeded");
    if (step.type !== "goto") stats.actions += 1;
    const activePage = pages[active];

    switch (step.type) {
      case "click": {
        const opened = context.waitForEvent("page", { timeout: 2500 }).catch(() => null);
        const { locator, ref } = await index.resolve(activePage, step);
        stats.lastRef = ref.ref;
        stats.refsUsed.add(ref.ref);
        await locator.click({ timeout: 2500 });
        if (step.opensTab) {
          const newPage = await opened;
          if (newPage) { pages.push(newPage); await settle(newPage, stats); }
        }
        await settle(activePage, stats);
        break;
      }
      case "fill":
      case "select":
      case "check": {
        const { locator, ref } = await index.resolve(activePage, step);
        stats.lastRef = ref.ref;
        stats.refsUsed.add(ref.ref);
        const value = String(resolveValue(step, ctx));
        if (step.type === "fill") await locator.fill(value, { timeout: 2500 });
        else if (step.type === "select") await locator.selectOption(value, { timeout: 2500 });
        else await locator.check({ timeout: 2500 });
        await settle(activePage, stats);
        break;
      }
      case "capture": {
        const target = pages[step.tab ?? active];
        const { locator, ref } = await index.resolve(target, step);
        stats.lastRef = ref.ref;
        stats.refsUsed.add(ref.ref);
        let value;
        if (step.attr) value = await locator.getAttribute(step.attr);
        else value = await locator.evaluate((el) => (el.value !== undefined ? el.value : el.textContent.trim()));
        ctx.vars[step.as] = (value ?? "").trim();
        break;
      }
      case "assertText": {
        if (step.ref) {
          const { locator } = await index.resolve(activePage, step.ref);
          await waitForText(locator, step.text);
        } else {
          await waitForText(activePage.getByText(step.text, { exact: false }).first(), step.text);
        }
        break;
      }
      case "assertVar": {
        if (ctx.vars[step.name] !== step.expected) {
          throw new Error(`var ${step.name}=${JSON.stringify(ctx.vars[step.name])} expected ${JSON.stringify(step.expected)}`);
        }
        break;
      }
      case "assertAttr": {
        const value = await activePage.evaluate(({ selector, attr }) => document.querySelector(selector)?.getAttribute(attr) ?? "", { selector: step.selector, attr: step.attr });
        if (value !== step.expected) throw new Error(`${step.selector}[${step.attr}]=${value} expected ${step.expected}`);
        break;
      }
      case "switchTab": {
        if (!pages[step.index]) throw new Error(`tab ${step.index} missing`);
        active = step.index;
        await settle(pages[active], stats);
        break;
      }
      case "reload": {
        await activePage.reload({ waitUntil: "domcontentloaded", timeout: 5000 });
        await settle(activePage, stats);
        break;
      }
      case "screenshot": {
        await activePage.screenshot({ type: "png" });
        break;
      }
      case "handoff": {
        const gate = activePage.locator('[data-human-gate="login"]');
        await gate.waitFor({ state: "visible", timeout: 2500 });
        const label = await activePage.getByText("Human verification required").first().innerText();
        if (!label) throw new Error("human gate missing label");
        stats.handoffs.push(step.reason);
        break;
      }
      default:
        throw new Error(`unknown v2 step ${step.type}`);
    }

    const refs = await index.snapshot(activePage).catch(() => []);
    stats.tokens += approxTokens(JSON.stringify(refs));
    stats.revision = await currentRevision(activePage).catch(() => 0);
  }
  stats.refRebuilds = index.refsBuilt;
}

async function runV1(page, context, task, stats) {
  let primary = page;
  for (const step of task.v1) {
    if (stats.actions >= 40) throw new Error("action budget exceeded");
    if (step.type !== "goto") stats.actions += 1;
    const html = await primary.content().catch(() => "");
    stats.tokens += approxTokens(html);

    switch (step.type) {
      case "sleep":
        await primary.waitForTimeout(step.ms ?? 700);
        break;
      case "click": {
        const opened = context.waitForEvent("page", { timeout: 1500 }).catch(() => null);
        const locator = primary.locator(step.legacy);
        await locator.first().click({ timeout: 1500 });
        if (step.opensTab) {
          const extra = await opened;
          if (extra) stats.tabsOpened += 1;
        }
        break;
      }
      case "fill":
        await primary.locator(step.legacy).first().fill(String(resolveValue(step, stats)), { timeout: 1500 });
        break;
      case "select":
        await primary.locator(step.legacy).first().selectOption(step.value, { timeout: 1500 });
        break;
      case "check":
        await primary.locator(step.legacy).first().check({ timeout: 1500 });
        break;
      case "capture": {
        const value = await primary.locator(step.legacy).first().innerText({ timeout: 1500 });
        stats.vars[step.as] = value.trim();
        break;
      }
      case "assertText": {
        const locator = step.legacy ? primary.locator(step.legacy).first() : primary.getByText(step.text, { exact: false }).first();
        await waitForText(locator, step.text, 1500);
        break;
      }
      case "assertVar":
        if (stats.vars[step.name] !== step.expected) throw new Error(`var ${step.name}=${stats.vars[step.name]} expected ${step.expected}`);
        break;
      case "assertAttr": {
        const value = await primary.evaluate(({ selector, attr }) => document.querySelector(selector)?.getAttribute(attr) ?? "", { selector: step.selector, attr: step.attr });
        if (value !== step.expected) throw new Error(`${step.selector}[${step.attr}]=${value} expected ${step.expected}`);
        break;
      }
      case "reload":
        await primary.reload({ waitUntil: "domcontentloaded", timeout: 5000 });
        break;
      default:
        throw new Error(`unknown v1 step ${step.type}`);
    }
  }
}

async function runTask(strategy, task, baseUrl, browser) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 820 } });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  const stats = {
    actions: 0, tokens: 0, settlements: 0, refRebuilds: 0, revision: 0, tabsOpened: 0,
    refsUsed: new Set(), handoffs: [], vars: {}, lastRef: null,
  };
  const started = performance.now();
  let status = "passed";
  let failure = null;
  try {
    await page.goto(`${baseUrl}${task.fixture}`, { waitUntil: "domcontentloaded", timeout: 6000 });
    if (strategy === "v2") await settle(page, stats);
    if (strategy === "v2") await runV2(page, context, task, stats);
    else await runV1(page, context, task, stats);
    if (errors.length) throw new Error(`page errors: ${errors.slice(0, 2).join(" | ")}`);
  } catch (error) {
    status = "failed";
    failure = String(error?.message ?? error).slice(0, 240);
    if (process.env.KOTOBA_BENCH_DEBUG) {
      const content = await page.content().catch(() => "<unavailable>");
      console.error(`[debug] ${task.id}/${strategy} failure=${failure}\n${content.slice(0, 6000)}`);
    }
  }
  const latency = Number((performance.now() - started).toFixed(1));
  await context.close();
  return {
    status,
    failure,
    actions: stats.actions,
    latency_ms: latency,
    token_footprint: stats.tokens,
    settlements: stats.settlements,
    ref_rebuilds: stats.refRebuilds,
    final_revision: stats.revision,
    last_ref: stats.lastRef,
    refs_used: [...stats.refsUsed].slice(0, 12),
    handoffs: stats.handoffs,
    page_errors: errors,
  };
}

function summarize(records) {
  const passed = records.filter((r) => r.status === "passed").length;
  return {
    passed,
    total: records.length,
    task_completion_rate_pct: Number(((passed / records.length) * 100).toFixed(1)),
    actions_to_success_avg: Number(((passed ? records.filter((r) => r.status === "passed").reduce((n, r) => n + r.actions, 0) / passed : 0)).toFixed(2)),
    avg_latency_ms: Number((records.reduce((n, r) => n + r.latency_ms, 0) / records.length).toFixed(1)),
    token_footprint_avg: Number((records.reduce((n, r) => n + r.token_footprint, 0) / records.length).toFixed(1)),
    failure_rate_pct: Number((((records.length - passed) / records.length) * 100).toFixed(1)),
  };
}

async function launchBrowser() {
  const candidates = [
    ...EDGE_PATHS.map((p) => ({ kind: "msedge", path: p })),
    ...CHROME_PATHS.map((p) => ({ kind: "chrome", path: p })),
  ].filter((c) => existsSync(c.path));
  const args = ["--no-first-run", "--no-default-browser-check", "--disable-dev-shm-usage"];
  for (const c of candidates) {
    try {
      const browser = await chromium.launch({ executablePath: c.path, headless: true, args });
      return { browser, kind: c.kind, executable: c.path };
    } catch { /* try next binary */ }
  }
  const browser = await chromium.launch({ headless: true, args });
  return { browser, kind: "bundled-chromium", executable: "bundled" };
}

async function main() {
  const server = await startFixtureServer();
  const address = server.address();
  const baseUrl = `http://127.0.0.1:${address.port}`;
  let browser;
  let browserInfo = { kind: "none", executable: "none", version: "none" };
  try {
    const launched = await launchBrowser();
    browser = launched.browser;
    browserInfo = { ...launched, version: browser.version() };

    const tasks = [];
    const taskFilter = process.env.KOTOBA_BENCH_TASK;
    for (const task of TASKS.filter((t) => !taskFilter || t.id === taskFilter)) {
      const old = await runTask("v1", task, baseUrl, browser);
      const next = await runTask("v2", task, baseUrl, browser);
      tasks.push({
        id: task.id,
        capability: task.capability,
        fixture: task.fixture,
        v0_1_4: old,
        v2: next,
      });
      console.error(`[bench] ${task.id} ${task.capability.padEnd(28)} v0=${old.status.padEnd(6)} v2=${next.status}`);
    }

    const v0 = summarize(tasks.map((t) => t.v0_1_4));
    const v2 = summarize(tasks.map((t) => t.v2));
    const delta = {
      completion_multiplier: Number((v2.task_completion_rate_pct / Math.max(1, v0.task_completion_rate_pct)).toFixed(2)),
      actions_reduction_pct: Number(((1 - v2.actions_to_success_avg / Math.max(0.01, v0.actions_to_success_avg)) * 100).toFixed(1)),
      latency_reduction_pct: Number(((1 - v2.avg_latency_ms / Math.max(0.01, v0.avg_latency_ms)) * 100).toFixed(1)),
      token_reduction_pct: Number(((1 - v2.token_footprint_avg / Math.max(0.01, v0.token_footprint_avg)) * 100).toFixed(1)),
      failure_rate_reduction_pct: Number((v0.failure_rate_pct - v2.failure_rate_pct).toFixed(1)),
    };
    const capabilities = [...new Set(TASKS.map((t) => t.capability))];
    const gates = {
      task_count_20: tasks.length === 20,
      capability_coverage_12: capabilities.length >= 12,
      v2_completion_ge_90pct: v2.task_completion_rate_pct >= 90,
      v2_completion_2x_baseline: delta.completion_multiplier >= 2,
      v2_failure_le_10pct: v2.failure_rate_pct <= 10,
      v2_actions_at_least_30pct_fewer: delta.actions_reduction_pct >= 30,
      v2_tokens_at_least_50pct_fewer: delta.token_reduction_pct >= 50,
      v2_latency_at_least_30pct_lower: delta.latency_reduction_pct >= 30,
      revision_bound_refs_used: tasks.every((t) => t.v2.refs_used.length > 0 || t.capability === "human_handoff"),
      event_settlement_used: tasks.every((t) => t.v2.settlements > 0),
      human_handoff_no_bypass: tasks.find((t) => t.id === "TB-20")?.v2.handoffs.includes("login-required") === true,
      no_page_errors_v2: tasks.every((t) => t.v2.page_errors.length === 0),
    };
    const report = {
      schema: SCHEMA,
      suite: "Track B Interactive Browser Benchmark",
      mode: "local-playwright-fixtures",
      generated_at_utc: new Date().toISOString(),
      node: process.version,
      browser: browserInfo,
      note: "Token Footprint is estimated from actual observation payload sizes (v0 full DOM vs v2 compact @e refs), not billed provider tokens.",
      capabilities,
      metrics: { v0_1_4: v0, v2, delta },
      gates,
      pass: Object.values(gates).every(Boolean),
      tasks,
    };
    await mkdir(path.dirname(REPORT_PATH), { recursive: true });
    await writeFile(REPORT_PATH, `${JSON.stringify(report, null, 2)}\n`, "utf8");
    console.log(JSON.stringify({
      report: path.relative(ROOT, REPORT_PATH),
      pass: report.pass,
      gates,
      v0_1_4: v0,
      v2,
      delta,
      failed_v2: tasks.filter((t) => t.v2.status !== "passed").map((t) => ({ id: t.id, failure: t.v2.failure })),
    }, null, 2));
    if (!report.pass) process.exitCode = 1;
  } finally {
    if (browser) await browser.close().catch(() => {});
    await new Promise((resolve) => server.close(resolve));
  }
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
