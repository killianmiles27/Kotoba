> **Historical design document.** Retained for design history; the current visual system is described in [`DESIGN.md`](../../DESIGN.md) at the repository root.

# Kotoba — Brutal Visual Audit & Total UI Revamp Blueprint

> **Prepared by:** Principal Product Design Audit  
> **Benchmark Bar:** Claude Desktop · Perplexity · Mistral Vibe · ChatGPT · Gemini  
> **Scope:** Complete shell architecture, color system, typography, composer, visual artifact previews, studios, split-pane behavior, and onboarding.

---

## Part 1: Brutal Pixel-by-Pixel Diagnosis (Why Kotoba Currently Feels "Vibe-Coded")

Put `redesign-home.png`, `m2-docs-studio.png`, `m3-slides.png`, `m3-sheets.png`, and `m1-onboarding.png` next to the 5 flagship reference apps and the gap is unmistakable. Kotoba doesn't look broken in any single line of CSS—it looks like **an AI-generated Tailwind template wrapped in a 2018 Electron shell**.

Here are the 9 specific defects dragging it below the flagship bar:

### 1. The Full-Width Horizontal Titlebar Cuts the App in Half (`Titlebar.tsx` + `App.tsx`)
- **What Kotoba does:** Renders a 40px `<header>` with `border-bottom: 1px solid var(--border)` spanning 100% of the window width *above* both the sidebar and the main canvas.
- **What ALL 5 flagship apps do:** **Zero** of them have a full-width horizontal titlebar dividing the sidebar from the top edge.
  - **Perplexity & Mistral Vibe:** The sidebar goes **100% full height to the top edge**, housing the brand mark on the left and `Search` + `Collapse` icons on the right. The main canvas has no horizontal header bar at all—only 1–2 tiny floating ghost icons in the top-right corner.
  - **Claude Desktop, ChatGPT & Gemini:** Full-bleed canvas with floating corner controls and a full-height left rail.
- **Why Kotoba's fails:** The horizontal divider creates an ugly T-junction grid, orphans the `PanelLeft` toggle *above* the Kotoba logo, wastes 40px of vertical height on every view, and permanently parks a hobbyist `Palette` (paintbrush) icon in the primary top chrome. No serious desktop app puts a theme-picker paintbrush next to Minimize/Maximize/Close.

### 2. The Broken, Dirty ASCII Backdrop (`AsciiBackdrop.tsx`)
- **What Kotoba does:** Renders faint gray grid dots across the empty home canvas plus a crooked, half-clipped ASCII owl box (`/\___/\ ( o : o ) /> [===] <\`) with floating katakana in the bottom-right corner (`redesign-home.png`).
- **Why it's awful:** The sparse dots read as **monitor dust, dead pixels, or JPEG compression noise**. The bottom-right owl box looks like a forgotten developer easter egg or broken terminal render. It actively undermines trust in a business/research workspace.
- **Verdict:** **Delete `AsciiBackdrop.tsx` and remove `asciiMode` from the store and settings completely.**

### 3. Shameless Claude Knockoff Palette (`index.css` — `Sumi`)
- **What Kotoba does:** Uses `--bg: #1e1d1b`, `--surface: #272623`, `--accent: #d97757` (literally Anthropic's exact terracotta hex), paired with `Newsreader` serif for `Good morning` and `How can I help you today?`
- **Why it's awful:** Anyone who has opened Claude Desktop immediately clocks Kotoba as a knockoff. Worse, in `m2-docs-studio.png`, `m3-slides.png`, and `m3-sheets.png`, the bright orange `+ New chat` button, `.pptx` / `.xlsx` export buttons, and `Ask Assistant` pill create harsh visual glare that Claude itself avoids.

### 4. Amateur Sidebar Chrome & Broken Logo Scaling (`Sidebar.tsx` + `KotobaLogo.tsx`)
- **Boxed `New chat` button:** Kotoba wraps `New chat` in a heavy `rounded-xl` bordered box (`var(--surface)` + `var(--border)`). In Perplexity and Mistral, `+ New` is a flat, borderless row with the exact same rhythm as the rest of the nav.
- **Redundant `Search` nav row:** `Search` occupies a full primary nav row with loud monospace `Ctrl K` text instead of sitting cleanly as a `16px` magnifying-glass icon in the top-right of the sidebar header (Perplexity / Mistral pattern).
- **Double-signaled `Pinned` section:** Uses a `Pin` icon next to the `Pinned` heading *and* an orange dot next to every pinned item—visual stuttering.
- **Logo defect (`KotobaLogo.tsx`):** Hardcodes `fill="#181715"` on the outer keycap `<rect>`, which breaks completely in Light mode. At `24px`, the pixel-grid `言` inside a rounded square with a bevel highlight and a yellow corner pixel turns into visual mud. Compare with Claude's bare starburst, Perplexity's bare geometric mark, and Mistral's bare `M`.

### 5. Overcrowded Composer That Breaks in Split-Pane Mode (`HomeView.tsx`)
- **What Kotoba does:** Crams **5 controls** inside the composer's bottom row (`+`, `Project ▾`, `Mic`, `Kotoba Fast (Mock) ▾`, and `↑`).
- **Look at `m2-docs-studio.png` and `m3-slides.png`:** The moment a studio opens on the right, the composer's bottom row **wraps onto two stacked rows** inside the box, turning the composer into a bloated, lopsided rectangle.
- **Look at Claude Desktop (`uploaded_media_3`):** Inside the composer is *only* `+` on the left and `Mic / Voice` on the right. `Project ▾` and the Model selector (`Opus 5.5 Medium` / `Auto`) sit **outside, directly below the composer** in a clean, borderless metadata row. That single structural choice makes the composer 2x calmer and completely immune to split-pane wrapping.
- **Border & radius:** `--border-strong: rgba(255,255,255,0.13)` + `rounded-[22px]` + heavy box-shadow looks like a generic web card rather than a precision desktop input.

### 6. Generic Tailwind AI Template Pills + Text-Only "Jump back in" Boxes (`HomeView.tsx`)
- **The 5 rainbow pills (`Write a Doc`, `Build Slides`, `Spreadsheet`, `Design`, `Whiteboard`):**
  - Wrap awkwardly: 4 pills on line 1, **1 orphan pill (`Whiteboard`)** centered on line 2. Nothing screams "AI-generated Tailwind landing page" louder than an orphan rounded-full outline pill.
  - Five different bright rainbow icon colors inside thin outlines look like a toy SaaS boilerplate. Compare with Mistral Vibe's and Gemini's **borderless ghost text rows**.
- **The `Jump back in` cards:**
  - Four cramped, text-only dark rectangles with a 14px Lucide icon on top-left and a muted word (`Doc`, `Slides`, `Sheet`, `Design`) on top-right.
  - **Actual layout bug in `m2-docs-studio.png`:** In compact mode, the 4-column card text (`Experiment`) literally **overflows its card border** and collides with `Infographic`!
  - Compare with **Claude Desktop's `Recent artifacts`**: 3 generous cards in a single row matching the composer width, each featuring a **muted color-tinted stage with an actual miniature visual render** of the artifact (mini dashboard wireframe, mini slide, mini document page) + a dark footer with title and relative timestamp (`16h ago`).

### 7. Studio & Split-Pane Micro-Defects (`m2-docs-studio.png`, `m3-slides.png`, `m3-sheets.png`)
- **Docs Studio:** The floating formatting toolbar (`H1 H2 B I ... Ask Assistant`) **overlaps and hides the bottom line of document text** (`Consistency beats intensity...`).
- **Slides Studio:** The bottom floating pagination pill wraps `1 /` and `4` onto **two vertical lines**! And the glaring orange `.pptx` button steals focus from the slide canvas.
- **Sheets Studio:** Clashing accent colors—emerald cell selection ring (`#56b698`) fighting a bright orange `.xlsx` button, plus heavy boxed borders around `A1` and the formula bar.
- **Split-Pane Left Column:** When a studio is open, the left pane still dumps the full `Good evening` greeting and 4 tall `Jump back in` cards stacked vertically, crowding the prompt experience.

### 8. Generic Shadcn Onboarding Modal (`m1-onboarding.png`)
- A flat 3×3 grid of 9 identical dark bordered cards with tiny orange-tinted icon squares. Zero visual hierarchy between primary cloud gateways (OpenRouter, Anthropic, ChatGPT) and local runtimes (Ollama, Strata).

---

## Part 2: Ownable, Business-Ready Brand Palette — **"Kuro-Matsu & Kin"**

### Competitive Landscape Avoidance
| App | Owned Palette | Kotoba Must Avoid |
|---|---|---|
| Claude | Warm brown-charcoal + Terracotta (`#D97757`) | Warm brown grays, terracotta/rust |
| ChatGPT | Pure black/neutral gray + Blue | Pure `#000` + cobalt/sky blue |
| Gemini | Dark navy + Cobalt/Violet glow | Navy backgrounds, blue/purple glows |
| Perplexity | Cool dark slate + Bright Teal (`#20B8CD`) | Cyan/teal primary brand accents |
| Mistral Vibe | Neutral charcoal + Bright Orange (`#FA520F`) | Neon/bright orange |

### Kotoba's Ownable Signature: **Deep Ink-Pine + Kintsugi Brass** (Dark) & **Kinari Washi + Antique Brass** (Light)
Inspired by **Kyoto architectural studios, Japanese ink-stone (*sumi*), dark cedar (*kuro-matsu*), and *kintsugi* burnished brass stationery**.
- **Distinctive & memorable:** Nobody in desktop AI owns deep pine-tinted ink + burnished brass.
- **100% business & 8-hour work ready:** The pine undertone in the dark surfaces is whisper-subtle (~5% saturation)—zero "gaming green" or gimmickry. Primary buttons remain crisp **high-contrast monochrome**, reserving Kintsugi Brass surgically for the brand mark, focus rings, active indicators, and subtle editorial accents.

### Exact Design Tokens (`src/index.css`)

#### Dark Mode — `Kuro-Matsu` (Default)
| Token | Hex / Value | Role & Contrast |
|---|---|---|
| `--bg` | `#111413` | Main workspace canvas (deep ink-pine) |
| `--bg-rail` | `#0C0E0D` | Full-height sidebar rail (1-step deeper architectural anchor) |
| `--surface` | `#181C1A` | Composer, artifact cards, modals, popovers |
| `--surface-2` | `#212724` | Active nav items, hover fills, secondary buttons |
| `--surface-hover` | `rgba(236, 238, 235, 0.05)` | Subtle ghost button & row hover |
| `--border` | `rgba(236, 238, 235, 0.07)` | Hairline structural dividers |
| `--border-strong` | `rgba(236, 238, 235, 0.13)` | Composer rim, modal borders, popovers |
| `--ink` | `#ECEEEB` | Primary text (15.2:1 on `--bg`) |
| `--ink-secondary` | `#B2B9B4` | Body copy, inactive nav labels (9.0:1 on `--bg`) |
| `--muted` | `#77807A` | Section headers, timestamps, placeholders (4.6:1 on `--bg`) |
| `--accent` | `#C9A55A` | **Kintsugi Brass** — logo mark, focus rim, caret, active dot (8.3:1) |
| `--accent-hover` | `#D8B66E` | Brass hover state |
| `--accent-soft` | `rgba(201, 165, 90, 0.12)` | Subtle brass highlight wash |
| `--accent-btn` | `#ECEEEB` | Primary CTA fill (Send, Export) — crisp monochrome |
| `--accent-btn-hover` | `#DCE0DB` | Primary CTA hover |
| `--accent-btn-ink` | `#0C0E0D` | Primary CTA text/icon |
| `--shadow-composer` | `0 12px 32px -12px rgba(0,0,0,0.5), inset 0 1px 0 rgba(255,255,255,0.035)` | Refined native elevation |
| `--shadow-popover` | `0 20px 48px -12px rgba(0,0,0,0.72)` | Floating menus & modals |

#### Light Mode — `Kinari Washi`
| Token | Hex / Value | Role |
|---|---|---|
| `--bg` | `#F7F6F2` | Warm unbleached washi canvas |
| `--bg-rail` | `#EFECE5` | Full-height sidebar rail |
| `--surface` | `#FFFFFF` | Composer, cards, modals |
| `--surface-2` | `#E6E2D9` | Active nav fills, secondary buttons |
| `--surface-hover` | `rgba(22, 27, 24, 0.045)` | Ghost hover |
| `--border` | `rgba(22, 27, 24, 0.08)` | Hairline dividers |
| `--border-strong` | `rgba(22, 27, 24, 0.15)` | Composer & popover rims |
| `--ink` | `#161B18` | Deep pine-ink primary text (15.8:1 on `--bg`) |
| `--ink-secondary` | `#424B46` | Secondary body |
| `--muted` | `#6D7771` | Labels & timestamps |
| `--accent` | `#9A742B` | **Antique Brass** (4.7:1 on `#FFFFFF`) |
| `--accent-hover` | `#805F20` | Antique brass hover |
| `--accent-soft` | `rgba(154, 116, 43, 0.10)` | Highlight wash |
| `--accent-btn` | `#161B18` | Primary CTA fill |
| `--accent-btn-hover` | `#28302B` | Primary CTA hover |
| `--accent-btn-ink` | `#F7F6F2` | Primary CTA text/icon |
| `--shadow-composer` | `0 8px 24px -10px rgba(22,27,24,0.10), 0 1px 2px rgba(22,27,24,0.04)` | Crisp paper elevation |
| `--shadow-popover` | `0 18px 40px -12px rgba(22,27,24,0.16)` | Menus & modals |

#### Mineral Studio Accents & Artifact Preview Tinted Frames
Desaturated mineral pigments that harmonize with Ink-Pine & Brass (never neon Tailwind defaults):

| Studio | Accent (Dark) | Accent (Light) | Preview Frame (Dark) | Preview Frame (Light) |
|---|---|---|---|---|
| **Docs** | `#C9A55A` (Brass) | `#9A742B` | `#231F16` | `#F3EDE0` |
| **Slides** | `#D0846C` (Clay) | `#A8583F` | `#251A17` | `#F4E7E2` |
| **Sheets** | `#5FA88E` (Celadon) | `#2A7B62` | `#15241F` | `#E2EFEA` |
| **Design** | `#8E86C9` (Wisteria) | `#6158A3` | `#1D1B2A` | `#EAE8F5` |
| **Whiteboard** | `#6C9EC4` (Mist) | `#3A6E94` | `#162029` | `#E4EDF4` |

*(Retain secondary themes only inside Settings → Appearance, never cluttering the titlebar; rename/refine the default theme to `kuromatsu`.)*

---

## Part 3: Pixel-Exact Architectural Revamp Spec

### 1. Frameless Full-Height Shell (`App.tsx` + Dissolving `Titlebar.tsx`)
Replace the vertical `[Titlebar / (Sidebar + Main)]` stack with a **horizontal full-height split**:

```
┌──────────────────┬────────────────────────────────────────────────────────┐
│ [Mark] Kotoba ⌕ ◫│ (transparent drag region, 44px)          🌐  —  □  ✕ │
│                  │                                                        │
│ + New chat       │                                                        │
│ ◫ Projects       │                     [Mark] Good morning                │
│ ⧉ Artifacts      │                                                        │
│                  │           ┌────────────────────────────────┐           │
│ Pinned           │           │ How can I help you today?      │           │
│   Sleep and...   │           │                                │           │
│                  │           │ +                          🎤 ↑│           │
│ Recents          │           └────────────────────────────────┘           │
│   Weekly meal... │           📁 Project ▾          Kotoba Fast ▾          │
│   Q3 launch...   │                                                        │
│                  │           Recent artifacts          + New ▾  View all  │
│                  │           ┌──────────┐ ┌──────────┐ ┌──────────┐       │
│                  │           │ [visual] │ │ [visual] │ │ [visual] │       │
│                  │           │ Title 16h│ │ Title 16h│ │ Title 16h│       │
│                  │           └──────────┘ └──────────┘ └──────────┘       │
├──────────────────┤                                                        │
│ ● 1 provider   ⚙ │                                                        │
└──────────────────┴────────────────────────────────────────────────────────┘
```

**Exact rules:**
- **Delete the full-width `<Titlebar />` border.** Zero horizontal line across the top of the app.
- **Root layout:** `flex h-full w-full flex-row overflow-hidden`.
- **Sidebar top drag strip:** `h-11` (`44px`), `data-tauri-drag-region`, `px-3`, `flex items-center justify-between`.
  - Left: `KotobaLogo` (`20px`, bare geometric mark) + `Kotoba` (`14px`, `font-semibold`, `tracking-[-0.015em]`, `var(--font-ui)` — NOT serif).
  - Right: Two `28×28px` ghost buttons (`rounded-md`, `color: var(--muted)`, hover `var(--ink)` + `var(--surface-hover)`): `Search` (`15px`, opens Command Palette `Ctrl+K`) and `PanelLeft` (`15px`, collapses sidebar).
- **Main canvas floating top bar (`h-11`, `44px`, `bg-transparent`, `border-none`, `data-tauri-drag-region`):**
  - **Top-left (`pl-3 flex items-center gap-1`):**
    - When sidebar is collapsed: show `PanelLeft` (`30×30px`) + `SquarePen` (`30×30px`, New chat) ghost buttons (exact Claude Desktop pattern).
    - When a conversation is active: show conversation title (`13px`, `font-medium`, `color: var(--ink-secondary)`, `max-w-[320px] truncate`) + optional project chip (`11px`, `6px` dot, `px-2 py-0.5 rounded-full bg-[var(--surface)]`).
  - **Top-right (`flex items-center`):**
    - `Globe` (Live Browser toggle, `30×30px` ghost button, active state `bg-[var(--surface-2)] text-[var(--ink)]`).
    - Subtle vertical hairline (`h-3.5 w-px mx-1.5 bg-[var(--border-strong)]`).
    - Native Windows controls (`w-[46px] h-[36px]` each, flush to top-right, crisp `12px` icons, `hover:bg-[var(--surface-hover)]`, Close `hover:bg-[#C42B1C] hover:text-white`).
  - **Removed from top bar:** The `Palette` theme button. Move Light/Dark toggle & theme picker into **Settings** and a quick **Appearance** row inside the sidebar footer menu.

---

### 2. Sidebar Architecture (`Sidebar.tsx`) & Logo Redesign (`KotobaLogo.tsx`)
- **Width:** `w-[236px]` (down from `244px`—tighter, matching Perplexity/Mistral proportions).
- **Surface:** `background: var(--bg-rail)`, `border-right: 1px solid var(--border)`.
- **Navigation Stack (`px-2 pt-1 flex flex-col gap-0.5`):**
  1. **Flat `+ New chat` row** — NO bordered box! `h-8 px-2.5 rounded-lg text-[13px] font-medium`, `SquarePen` (`15px`, `color: var(--accent)`), text `color: var(--ink)`, hover `bg-[var(--surface-hover)]`. Subtle `Ctrl N` shown on hover (`opacity-0 group-hover:opacity-100`).
  2. `Projects` — `h-8 px-2.5 rounded-lg text-[13px]`, `FolderKanban` (`15px`, `color: var(--muted)`).
  3. `Artifacts` — `h-8 px-2.5 rounded-lg text-[13px]`, `Layers` (`15px`, `color: var(--muted)`).
  - *(Search is now in the 44px sidebar header, freeing vertical space.)*
- **Pinned & Recents (`mt-5 px-2`):**
  - Section labels (`Pinned`, `Recents`): `px-2.5 mb-1 text-[11px] font-medium tracking-[0.02em] text-[var(--muted)]`. **Remove the redundant `Pin` icon next to `Pinned`.**
  - Conversation rows: `h-8 px-2.5 rounded-lg text-[13px] leading-none`, `color: var(--ink-secondary)`, hover `bg-[var(--surface-hover)] text-[var(--ink)]`.
  - Active row: `bg-[var(--surface)] text-[var(--ink)] font-medium`.
  - Pinned dot: Use a subtle `5px` brass dot (`var(--accent)`) only on pinned items, `mr-0.5`.
- **Footer (`h-12 px-2.5 border-t border-[var(--border)] flex items-center justify-between`):**
  - Left: Provider status trigger (`h-8 flex-1 rounded-lg px-2 flex items-center gap-2`, `6px` celadon dot when connected / brass dot when unconfigured, `12px font-medium`).
  - Right: Two `30×30px` ghost buttons: `Sun/Moon` (instant Light/Dark switch) and `Settings` (`15px`).
- **Logo Redesign (`KotobaLogo.tsx`):**
  - **Kill** the dark keycap box (`fill="#181715"`), top bevel highlight, and yellow corner pixel.
  - Replace with a **bare, razor-sharp geometric `言` monogram** built on a clean `24×24` vector grid (`stroke-width: 1.75`, crisp rounded caps, `fill="none" stroke="var(--accent)"` with a single solid brass top stroke/dot). Zero background box—renders crisply at `18px` (sidebar), `28px` (home greeting), and `32px` (onboarding) in both Dark and Light modes.

---

### 3. Home Empty State & Composer (`HomeView.tsx`)
- **Canvas:** Pure `--bg` (`#111413` / `#F7F6F2`). Delete `AsciiBackdrop`. Optional whisper-subtle radial glow behind the composer (`radial-gradient(560px circle at 50% 40%, rgba(201,165,90,0.032), transparent 70%)`, dark mode only).
- **Content column:** `max-w-[656px] w-full mx-auto px-6`, vertically centered with a slight upward optical offset (`pb-12`).
- **Greeting (`mb-6 flex items-center justify-center gap-3`):**
  - Bare `KotobaLogo` (`28px`) + `<h1 className="font-editorial text-[32px] font-normal tracking-[-0.02em] leading-tight text-[var(--ink)]">{greetingForHour()}</h1>`.
- **Composer Card (`rounded-[18px] bg-[var(--surface)] border border-[var(--border-strong)] shadow-[var(--shadow-composer)]`):**
  - Focus state: `focus-within:border-[rgba(201,165,90,0.42)]` (clean architectural focus, no thick browser outline).
  - Textarea: `px-4 pt-3.5 pb-2 min-h-[54px] text-[15px] leading-[1.55] text-[var(--ink)] placeholder:text-[var(--muted)]`.
  - **Internal bottom bar (`px-2.5 pb-2.5 flex items-center justify-between`):**
    - Left: ONLY `+` button (`32×32px rounded-lg`, opens attach + quick studio creation menu: *Attach file, New Doc, New Slides, New Sheet, New Design, New Whiteboard*).
    - Right: ONLY `Mic` (`32×32px rounded-lg`) + `Send / Stop` (`30×30px rounded-full`, `bg-[var(--accent-btn)] text-[var(--accent-btn-ink)]` when `hasDraft`, `bg-[var(--surface-2)] text-[var(--muted)]` when empty).
- **External Metadata Row directly below Composer (`mt-2.5 px-1.5 flex items-center justify-between text-[12.5px]`):**
  - Left: Borderless `Project ▾` trigger (`gap-1.5 text-[var(--muted)] hover:text-[var(--ink)]`).
  - Right: Borderless `ModelPickerPopover` trigger (`text-[var(--ink-secondary)] hover:text-[var(--ink)]`, e.g., `Kotoba Fast ▾`).
  - **Result:** Zero wrapping in split-pane mode; instant Claude-level calm.
- **Kill the 5 rainbow outline pills:**
  - Replace them with **nothing** when `recentArtifacts.length > 0` (the `+ New ▾` button in the `Recent artifacts` header + the composer `+` menu handle instant studio launch without cluttering the hero).
  - When a brand-new user has **zero** artifacts, show 3 ultra-clean **Mistral-style borderless ghost rows** below the metadata row (`h-9 px-2 rounded-lg text-[13px] text-[var(--muted)] hover:bg-[var(--surface-hover)] hover:text-[var(--ink)]`, icon + prompt text, zero borders).

---

### 4. Visual Artifact Preview Cards (`Recent artifacts`)
Match Claude Desktop's visual standard—**never** text-only Tailwind boxes.

- **Container:** `mt-10 w-full` (exact same `656px` width as the composer).
- **Header (`mb-3 flex items-center justify-between px-0.5`):**
  - Left: `Recent artifacts` (`12px`, `font-medium`, `color: var(--muted)`).
  - Right: `flex items-center gap-3 text-[12px]`:
    - `+ New ▾` (compact popover to launch Doc / Slides / Sheet / Design / Whiteboard).
    - `View all` (switches sidebar section to `artifacts`).
- **Grid:** `grid grid-cols-3 gap-3` (3 cards in one crisp horizontal row—never 4 squished columns).
- **Card Anatomy (`rounded-[14px] overflow-hidden border border-[var(--border)] bg-[var(--surface)] transition-all hover:border-[var(--border-strong)] hover:-translate-y-0.5`):**
  1. **Visual Preview Stage (`h-[104px] px-3 pt-3 overflow-hidden relative`, `background: var(--preview-frame-<kind>)`):**
     - Contains an inner floating miniature canvas (`w-full h-full rounded-t-[8px] border border-b-0 border-white/[0.08] bg-[#141716]` in dark / `bg-white` in light, `shadow-sm p-2.5 overflow-hidden`):
       - **Doc Preview:** Miniature serif title (`7px`, `font-medium`, actual `artifact.title`) + 4 micro-rendered text lines (`h-[3px] rounded-full bg-white/15` at 100%, 88%, 94%, 62% widths) with a tiny brass accent rule.
       - **Slides Preview:** Miniature 16:9 slide frame with a `2px` clay/brass top rule, bold `7px` centered title bar, and subtle subtitle lines.
       - **Sheet Preview:** Miniature 3-column × 4-row grid with hairline cell borders, tinted header row, and right-aligned celadon summary figures.
       - **Design / Whiteboard Preview:** Miniature bento/node layout (3 rounded wireframe blocks on a subtle micro-grid with connecting lines).
  2. **Footer Metadata Bar (`h-[38px] px-3 flex items-center justify-between gap-2 border-t border-[var(--border)] bg-[var(--surface)]`):**
     - Left: Single-line truncated title (`12.5px`, `font-medium`, `color: var(--ink)`).
     - Right: Relative timestamp (`11px`, `color: var(--muted)`, `shrink-0`, e.g., `16h ago`).

---

### 5. Studios, Split Pane & Onboarding Polish

#### Unified Studio Header (`DocsStudio`, `SlidesStudio`, `SheetsStudio`, `DesignStudio`, `WhiteboardStudio`)
- Height: `h-11` (`44px`), aligned seamlessly with the main canvas top bar, `px-3.5`, `border-b border-[var(--border)]`, `bg-[var(--bg)]`.
- Left: Studio icon (`15px`, muted mineral studio color) + artifact title (`13.5px`, `font-medium`, `text-[var(--ink)]`) + optional subtle pill (`16:9` / `Editing`, `text-[11px] bg-[var(--surface)] px-2 py-0.5 rounded-md text-[var(--muted)]`).
- Right: Secondary action (`.CSV`, `Present`) in ghost/subtle `--surface-2`, **Primary export (`.pptx`, `.xlsx`, `Export`) in crisp monochrome `--accent-btn` (`#ECEEEB` / `#0C0E0D`)—NO glaring orange buttons**, plus `Maximize2` and `X` (`28×28px` ghost icons).

#### Specific Studio Fixes
- **Docs Studio (`m2-docs-studio.png`):**
  - Remove the heavy outer card border around the document page; let the editorial column breathe directly on `--bg` (`max-w-[680px] mx-auto px-8 pt-10 pb-28`). The `pb-28` guarantees the floating formatting bar **never overlaps text**.
  - Restyle `Ask Assistant` inside the floating toolbar to monochrome `--accent-btn` or subtle brass-outlined pill (`bg-[var(--accent-soft)] text-[var(--accent)] border border-[rgba(201,165,90,0.25)]`).
- **Slides Studio (`m3-slides.png`):**
  - Add `whitespace-nowrap tabular-nums` to the bottom pagination pill (`1 / 4`) so it **never wraps onto two lines**.
  - Narrow the left thumbnail rail to `w-[164px]` with `bg-[var(--bg-rail)]`; active slide outline uses `1.5px solid var(--accent)`.
- **Sheets Studio (`m3-sheets.png`):**
  - Replace boxed `A1` and formula bar borders with a single crisp `h-9 border-b border-[var(--border)]` formula strip.
  - Keep active cell selection ring in `--studio-sheet` (Celadon `#5FA88E`) and eliminate the clashing orange `.xlsx` button.

#### Split-Pane Left Column (`compact={true}`)
- When a studio or browser pane is open on the right and there is no active chat thread yet:
  - **Hide the `Recent artifacts` card grid** (eliminates the vertical card stack and text-clipping bug seen in `m2-docs-studio.png`).
  - Show only the compact greeting (`22px`) + the clean composer + external metadata row (which now fits cleanly on one line down to `300px` width).

#### Onboarding Modal (`m1-onboarding.png`)
- Replace the flat 3×3 identical card grid with a **2-tier layout** inside a `max-w-[640px] rounded-[20px] p-6` modal:
  - **Header:** Bare `KotobaLogo` (`24px`) + `Connect a model provider` (`18px font-semibold`) + 1-line subtitle.
  - **Tier 1 — Recommended Gateways (3-column featured cards):** `OpenRouter`, `Anthropic`, `ChatGPT Subscription`—slightly taller, subtle `--surface-2` hover, crisp monochrome/brand icon without orange square badges.
  - **Tier 2 — Direct & Local Runtimes (2-column compact rows, `h-12`):** `Ollama (Local)`, `Strata (Local)`, `Mistral`, `OpenCode Go`, `Command Code`, `OpenAI-Compatible`.
  - **Footer:** Right-aligned `Skip for now` ghost button (`text-[13px] text-[var(--muted)] hover:text-[var(--ink)]`).

---

## Part 4: Implementation Priority Checklist

| Priority | Change | Files Touched | Impact |
|---|---|---|---|
| **P0** | Dissolve full-width `<Titlebar />` into frameless full-height sidebar + floating canvas controls | `src/App.tsx`, `src/app/Titlebar.tsx`, `src/app/Sidebar.tsx` | Eliminates 50% of the "Electron boilerplate" feel immediately |
| **P0** | Delete `AsciiBackdrop.tsx` & `asciiMode`; apply **Kuro-Matsu & Kin** / **Kinari Washi** palette | `src/index.css`, `src/theme/AsciiBackdrop.tsx`, `src/lib/store.ts` | Kills Claude knockoff + broken dot/owl clutter |
| **P0** | Redesign `KotobaLogo.tsx` (bare geometric `言`, zero hardcoded dark box) | `src/theme/KotobaLogo.tsx` | Fixes Light mode & elevates brand mark to flagship tier |
| **P1** | Clean Composer + External Metadata Row (`Project ▾` / `Model ▾` below composer) | `src/app/HomeView.tsx`, `src/features/chat/ModelPickerPopover.tsx` | Matches Claude Desktop calm & fixes split-pane wrapping |
| **P1** | Replace 5 rainbow pills + text-only cards with **3-col Visual Artifact Preview Cards** | `src/app/HomeView.tsx`, new `ArtifactPreviewCard.tsx` | Transforms home screen from Tailwind template to flagship desktop app |
| **P2** | Fix Docs toolbar overlap, Slides `1 / 4` wrap, monochrome export CTAs, 2-tier Onboarding | `DocsStudio.tsx`, `SlidesStudio.tsx`, `SheetsStudio.tsx`, `OnboardingModal.tsx` | Eliminates all remaining studio micro-defects |
