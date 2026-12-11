> **Historical design document.** This "Apsis"-era branding guide is superseded by [`DESIGN.md`](../../DESIGN.md) and [`PRODUCT.md`](../../PRODUCT.md) at the repository root. Retained for design history.

# APSIS — Canonical Brand & Desktop UI Architecture Guide

> **Synthesized from:** Claude Opus 5.5 + Codex Sol 6.2 Medium + Gemini 4 Neon (AGY)  
> **Purpose:** Durable visual identity, token system, interaction grammar, and component handoff contract so any human or coding agent can extend Apsis consistently without drifting back into generic dark SaaS UI.

---

## 1. Brand Thesis — *"Quiet Core, Loud Rim"*

**Apsis** is the point in an orbit nearest to (periapsis) or farthest from (apoapsis) the body it circles.
- **The Metaphor:** Your work (prose, slides, spreadsheets, diagrams, research) is the **planet body** — calm, crisp, and effortlessly readable for 8-hour sessions. **Apsis** is the **orbital instrument** around it: it approaches when acting (violet), settles when idle (cobalt/cyan), and carries bold visual craft at the periphery without ever blocking reading or editing.
- **ASCII as a Material, Not Wallpaper:** The density ramp `  . : - = + * # % @` (`STRATA_RAMP` in `src/theme/strata.ts`) is Apsis's signature visual material — powering the 3D Saturn canvas, the progressive conversation starfield, streaming strata-wave loaders (`. : - = + = - : .`), and telemetry meters.
- **Distinct from Hermes Agent:** Matches Hermes's level of visual confidence and instant screenshot recognizability, using **zero** mythological or borrowed motifs — anchored 100% in orbital mechanics, horizontal cobalt-cyan ASCII strata, and prismatic ring optics.

---

## 2. Identity Assets

### 2.1 Primary Mark (`src/theme/KotobaLogo.tsx` / `ApsisMark`)
- **Geometry:** Banded planetary sphere (horizontal strata strokes) intersected by a tilted open orbital ring (`+24°` upper-left → lower-right roll) with a single **apsis node** (`#67D5F7` cyan at rest, `#B982F6` violet while thinking, `#5CE5A8` mint on completion).
- **Wordmark:** `APSIS·` — crisp geometric display/mono with a trailing cyan apsis dot (`·`), used in the rail header, onboarding, and splash lockups.
- **Native Windows App Icon (`src-tauri/icons/`):** Rounded `#07070E` deep-void square housing the cobalt-to-cyan banded Saturn and orbital ring + cyan apsis node, exported cleanly across `16 / 24 / 32 / 48 / 64 / 128 / 256px` inside `icon.ico` and `32x32.png`, `128x128.png`, `128x128@2x.png`, `icon.png`.

---

## 3. Color System & Strict Glint Grammar (`src/index.css`)

### 3.1 Layers (Void Default)
| Role | Token | Value | Usage |
| :--- | :--- | :--- | :--- |
| **Abyssal Void** | `--bg` | `#07070E` | Window & cosmos canvas ground |
| **Instrument Rail / Strip** | `--rail-bg` | `#080912` | Left navigation rail & bottom 24px telemetry strip |
| **Translucent Glass** | `--surface` | `rgba(11, 14, 27, 0.84)` | Over-cosmos panels (`.ap-glass`, `blur(12px)`) |
| **Solid Surface** | `--surface-solid` | `#0D1020` | Composer, dialogs, menus, studio sheets |
| **Hairline / Emphasis** | `--border` / `--border-strong` | `#1C2440` / `#2F3E6B` | Structural seams & focusable rims |
| **Inks** | `--ink` / `--ink-secondary` / `--muted` | `#ECF2FF` / `#A8B9DC` / `#7688B0` | Reading (≥14:1), secondary (≥9:1), metadata (≥5:1) |
| **Structural Cobalt** | `--accent-btn` / `--accent` | `#4F86F7` / `#64B8FF` | Primary actions, links, active states |

### 3.2 Three Prismatic Glints — Three Meanings (Never Decorative)
| Glint | Token | Hex | Allowed Meaning |
| :--- | :--- | :--- | :--- |
| **Ion Violet** | `--presence` | `#B982F6` | **AI is acting right now** (presence cursor, streaming rim, thinking wave, active dictation) |
| **Aurora Mint** | `--presence-mint` | `#5CE5A8` | **Live link / verified / saved** (connected provider dot, completed tool check, saved tick) |
| **Glacial Cyan** | `--presence-cyan` | `#67D5F7` | **Your locus** (focus ring, text caret, active rail tick, wordmark apsis node) |

### 3.3 Desaturated Planetary Studio Accents (Never Collide with Glints)
- **Docs:** `#8FB3FF` (Periwinkle paper)
- **Slides:** `#F2A37A` (Warm ember counterpoint)
- **Sheets:** `#7FD1B9` (Sea-glass)
- **Design:** `#E58FD0` (Nebula rose)
- **Whiteboard:** `#E8D48A` (Chalk gold)

---

## 4. Typography (`index.html`, `src/index.css`)
- **UI & Chrome (`--font-ui`):** `Golos Text`, `Segoe UI Variable Text`, `Noto Sans JP`, sans-serif.
- **Telemetry, Wordmark, Code & ASCII (`--font-mono`):** `JetBrains Mono`, `Cascadia Mono`, Consolas, monospace (`tabular-nums`).
- **Docs Studio Prose (`--font-serif`):** `Literata` (optical-size book serif), Georgia, serif.

---

## 5. Signature Desktop Chrome
1. **Frameless Titlebar (`36px`, `src/app/Titlebar.tsx`):**
   - Left: mission path (`apsis // orbital desk` or `Project ▸ Thread title`).
   - Center: subtle violet **strata wave** (`. : - = + = - : .`) only while streaming.
   - Right: workspace pane toggle + true **Windows 11-proportioned `46×36px` caption controls** (crisp 10–11px balanced strokes, clean hover, `#C42B1C` close).
2. **Navigation Rail (`236px`, `src/app/Sidebar.tsx`):**
   - Header: `ApsisMark` + `APSIS·` wordmark + search/collapse icons.
   - Section headers use hairline instrument rules (`Pinned ──────`, `Recent ──────`).
   - Footer: provider beacon (mint connected / violet unconfigured) + Saturn Cosmos mode toggle (`Vivid / Subtle / Off`) + Settings.
3. **Bottom Telemetry Strip (`24px`, `src/app/TelemetryBar.tsx`):**
   - Left: `● linked` / `○ offline` + active model + effort.
   - Center: live streaming wave or active studio status.
   - Right: conversation turn depth (`depth N`), live star count (`✦ N`), and `Ctrl+K`.
4. **Composer ("Docking Port", `src/app/HomeView.tsx`):**
   - Solid/glass housing with a **16px leading cobalt apsis tick** on the upper rim and a **prismatic conic border** (`@property --rim-angle`) that stays quiet at rest, gently wakes on focus, and shifts violet↔mint while streaming.
5. **Mission-Log Chat Turns (`src/features/chat/ChatThread.tsx`):**
   - Left orbit gutter with `T+01` turn index, continuous hairline orbit rule, and status node (hollow when complete, violet while streaming). User turns sit in compact glass plates; assistant turns read cleanly on a dark readability backing with zero generic chat bubbles.
6. **Studios (`DocsStudio`, Slides, Sheets, Design, Whiteboard, Browser):**
   - Docked top formatting ribbons (never floating pills that obscure text).
   - **Docs Studio** includes a one-click **`Light paper` / `Void page`** toggle.

---

## 6. Cosmos Engine & Progressive Accretion Starfield (`src/theme/SaturnAsciiCanvas.tsx`)
- **Single `<canvas>` loop** rendering both the **3D ASCII Saturn** (upper-left → lower-right `+24°` tilt, Cassini Division, sphere occlusion with zero notch) and the **Deterministic Progressive Starfield**.
- **Seed & Stability:** `FNV-1a(conversationId || "apsis-home")` → `mulberry32` + R2 low-discrepancy sequence `(i·0.7548776662, i·0.5698402910) mod 1`. Prefix-stable: adding new turns appends stars without moving any existing star.
- **Progression Curve:** `stars = 14 + floor(220 * (1 - exp(-turns / 18)))` (plus `+1` prismatic beacon `✦` per artifact and turn milestones at 10, 25, 50).
- **Work-Safety Contract:** Pauses completely when `document.hidden` or `prefers-reduced-motion: reduce`; masks the central chat reading corridor so stars never collide with prose; zero stars rendered behind studios or browser.

---

## 7. Agent Handoff Checklist (For Future Agents)
- Always use semantic tokens from `src/index.css` (`--ink`, `--surface`, `--presence`, `--studio-*`) — never hardcode hex colors in React components outside `src/theme/SaturnAsciiCanvas.tsx`.
- Keep all existing `data-testid` attributes, Tauri IPC commands (`src/lib/ipc.ts`), and Zustand actions (`src/lib/store.ts`) intact.
- Run `npm run typecheck` and `impeccable detect --json --changed` after any UI edit.
