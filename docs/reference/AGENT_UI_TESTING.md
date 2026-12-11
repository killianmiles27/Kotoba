> **Reference.** This note describes the agent UI-testing harness in `scripts/ui-qa.mjs`. Treat the script itself as authoritative if commands shown here have evolved.

# Token-Efficient Agent UI Testing & Self-Inspection Harness

To let the coding agent build, test, and visually polish this desktop app **without burning huge token budgets on slow OS-level Computer Use**, the repository includes a **3-tier self-inspection harness** built directly into the Tauri v2 + WebView2 dev workflow.

---

## Why This Beats Computer Use by 10x–50x

| Approach | Typical Cost per Check | Speed | Precision |
| :--- | :--- | :--- | :--- |
| Full-screen Computer Use screenshots | ~1,500–4,000 tokens/step | Slow (2–5s/step) | Guesses pixel coordinates; misses subtle overflow |
| **Our 3-Tier CDP + A11y + Layout Linter** | **~150–400 tokens/check** | **Instant (<200ms)** | Exact semantic refs (`e12`), exact CSS overflow/contrast math, targeted crops only when needed |

---

## Tier 1: Accessibility Tree Snapshots & Deterministic Control (Zero Vision Tokens)

Because Tauri v2 on Windows runs on **Chromium WebView2**, enabling remote debugging gives Playwright direct access to every window and child webview!

### 1.1 Launch in QA Mode (Windows PowerShell)
```powershell
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9222"
$env:APP_QA_MODE = "1"
cargo tauri dev
```
*(In `APP_QA_MODE=1`, the Rust backend also exposes a local-only dev RPC on `127.0.0.1:9333` for seeding mock providers, injecting fake streaming LLM responses without spending real API money, and resetting SQLite test fixtures!)*

### 1.2 The `scripts/ui-qa.mjs` CLI Tool
The coding agent must build and use `scripts/ui-qa.mjs` (a ~200-line Node script using `playwright-core` `chromium.connectOverCDP('http://127.0.0.1:9222')`, modeled after `@playwright/cli`'s ultra-lean output):

```bash
# 1. Print compact YAML accessibility tree with deterministic short refs (e1, e2, ...)
node scripts/ui-qa.mjs snapshot

# 2. Interact deterministically by ref (no pixel guessing)
node scripts/ui-qa.mjs click e14
node scripts/ui-qa.mjs fill e18 "Write a 3-slide summary about sleep"
node scripts/ui-qa.mjs press Enter

# 3. Inspect console errors, failed network/IPC calls, and active pane state
node scripts/ui-qa.mjs logs

# 4. Resize window to test responsive breakpoints
node scripts/ui-qa.mjs viewport 1024 700
```

**Example Compact Output (~180 tokens total):**
```yaml
page: "Main Workspace (1440x900)"
refs:
  e1: button "Toggle sidebar"
  e2: button "New chat"
  e3: textbox "How can I help you today?" [focused]
  e4: button "Attach file"
  e5: button "Voice input"
  e6: combobox "Model selector: Claude Sonnet (Medium)"
  e7: region "Right Pane: Docs Studio — Sleep and Academic Performance"
  e8: button "Export"
  e9: button "Ask Assistant"
errors: []
```

---

## Tier 2: Automated "Ugly UI" & Layout Linter (Zero Vision Tokens!)

Instead of asking a vision model to squint at screenshots for broken CSS, `node scripts/ui-qa.mjs audit` injects a fast DOM/CSS geometry inspector into the live WebView2 page and returns a concise JSON report of **every visual defect**:

```bash
node scripts/ui-qa.mjs audit --viewports 1024x700,1440x900,1920x1080
```

### What `ui-qa audit` Automatically Detects
1. **Horizontal & Vertical Overflow / Clipping:**
   - Flags any visible element where `scrollWidth > clientWidth + 2` (outside intentional scrollable containers) or text clipped outside its parent card/button.
2. **Overlapping Interactive Controls:**
   - Computes `getBoundingClientRect()` for all visible buttons, inputs, pills, and floating toolbars; flags accidental bounding-box collisions (e.g., floating `Ask Assistant` toolbar covering the last line of text!).
3. **Broken Media & Empty Canvases:**
   - Flags `<img>` with `naturalWidth === 0`, `<svg>` with `0×0` bounding box, or `<canvas>` stuck blank.
4. **Typography & Contrast Hygiene:**
   - Computes foreground vs effective background luminance for visible text nodes; flags WCAG contrast violations (`< 4.5:1` for body text, `< 3.0:1` for large text/controls), while explicitly ignoring the intentional `data-decorative="ascii-backdrop"` layer.
5. **Layout Stability & Alignment:**
   - Detects unbalanced spacing, buttons smaller than `28×28px` click targets, and missing `aria-label` attributes on icon-only buttons.
6. **Runtime Cleanliness:**
   - Fails if there are any `console.error`, uncaught exceptions, React hydration/key warnings, or failed Tauri `invoke()` IPC errors.

**Rule for the Coding Agent:** Fix every Tier 2 `audit` violation to **0 issues** before ever requesting a screenshot!

---

## Tier 3: Targeted Visual Polish Sign-Off (Minimal Vision Tokens)

Once Tier 1 (functional flow) and Tier 2 (geometry/contrast/console audit) are 100% green, the agent can perform a **final aesthetic review** using minimal vision tokens:

```bash
# Capture a single downscaled screenshot (max 1280px wide, compressed PNG/WebP)
node scripts/ui-qa.mjs screenshot --out .qa/home.png --max-width 1280

# Or capture ONLY a specific component/studio pane (tiny token cost!)
node scripts/ui-qa.mjs screenshot --selector "[data-testid='docs-studio']" --out .qa/docs.png
```

- **Slide & Infographic Self-Check:** The exact same headless/CDP screenshot helper can render a 3×3 contact sheet (`sheet.png`) of generated slides so both the coding agent (during dev) and the end-user's AI assistant (at runtime) can verify visual hierarchy in a **single image call**.

---

## Deterministic Mock Provider for Fast CI & Agent Testing

In `APP_QA_MODE=1`, the Rust backend registers a built-in **`Mock Studio Provider`** that streams realistic, deterministic responses (including OpenUI charts, Doc outlines, Slide HTML, Sheet formulas, and Browser actions) at configurable speed (`instant` or `realistic`). This lets the coding agent test every single studio, animation, and cursor state in seconds with **zero API key spend**.
