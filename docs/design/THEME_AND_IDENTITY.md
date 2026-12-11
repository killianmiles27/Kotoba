> **Historical design document.** These pre-launch naming and theme proposals are superseded by [`DESIGN.md`](../../DESIGN.md) and [`PRODUCT.md`](../../PRODUCT.md) at the repository root. Retained for design history.

# Brand Names, Visual Themes & Reactive ASCII Background Spec

This document proposes **app name ideas**, **retro-modern logo concepts**, **3 distinct visual theme directions**, and the **complete technical specification for the opt-in Contextual Reactive ASCII/Kana Background Engine**.

---

## 1. App Name Ideas (Before Creating the GitHub Repo)

### Group A: Retro Japanese PC / Typography-Inspired (Matches the Retro Kana/ASCII Vibe)
1. **Kana** *(カナ / 仮名)* — Short, warm, effortless to pronounce, nods directly to Japanese syllabary & retro PC-98 computing. Logo: a crisp 8×8 pixel-art katakana `カ` inside a rounded CRT-keycap frame.
2. **Kotoba** *(コトバ / 言葉 — "words/language")* — Friendly, human, literary. Logo: minimalist retro stamp (`言` or `コ`) with a warm amber cursor blink.
3. **Suzu** *(スズ / 鈴 — "bell")* — Crisp, light, nimble (evokes a lightweight, fast desktop app). Logo: geometric retro pixel bell / katakana `ス`.
4. **Hanko** *(ハンコ / 判子 — Japanese signature stamp)* — Signals authorship, craftsmanship, and documents/slides/designs. Logo: rounded vermilion square seal with a tiny retro glyph.
5. **PC-Kana / KanaDesk** — Explicitly signals "desktop studio" + retro Japanese character charm.
6. **Moji** *(モジ / 文字 — "character/glyph")* — Directly ties to both writing documents AND the reactive ASCII/kana background! Logo: a glowing retro CRT character cell (`文` / `モ`) with a blinking underscore.

### Group B: Warm, Everyday Consumer Polish (Approachable for Non-Technical Users)
7. **Looma** — Soft, approachable, implies weaving docs, slides, and research together.
8. **Folio** — Clean, classic, immediately communicates documents, decks, and workspace craft.
9. **SoraDesk / Kumo** *(クモ — "cloud", ironic/playful for BYOK local-first)* — Light and airy.
10. **Tama** *(タマ)* — Cute, memorable, retro-computing friendly (like Tamagotchi / classic Mac charm).
11. **Vellum** — Editorial, tactile paper craft (great for Docs + Slides + Design).
12. **Nori** *(ノリ)* — Short, punchy, playful, memorable.

> **Top 3 Recommendations for Your Vibe:**
> - **Moji** *(best tie-in between documents, writing, and the reactive retro ASCII/Japanese glyph identity)*
> - **Kana** *(cleanest, most iconic 4-letter name with instant logo appeal)*
> - **Hanko** *(most distinctive visual mark — a warm vermilion/terracotta stamp in the sidebar & app icon)*

---

## 2. Logo Concept (Retro PC-Style Japanese Character)

- **Visual Direction:** Inspired by **NEC PC-98 / Sharp X68000 / early Mac Susan Kare icons**, modernized with razor-sharp vector crispness (never muddy or tacky).
- **Mark:** A rounded-square "keycap" or `hanko` seal containing a crisp geometric 12×12 pixel-grid Japanese character (e.g., `モ` for Moji, `カ` for Kana, or `言` for Kotoba) rendered in warm vermilion-terracotta (`#E06C4A`) on deep warm obsidian (`#181715`), with a tiny animated blinking terminal caret when the AI is actively thinking!
- **App Icon (`.ico` / `.png`):** High-contrast, instantly recognizable in the Windows taskbar at 16×16 and 32×32 pixels.

---

## 3. Three Distinct Visual Theme Directions

All themes ship with **both Dark and Light modes** and share the same calm, generous whitespace and Claude-level typographic clarity — avoiding generic "purple neon SaaS AI" clichés.

### Theme 1: **Sumi & Phosphor** *(Recommended Default — Warm Editorial + Subtle Retro PC Soul)*
- **Vibe:** Like a warm, quiet Japanese stationery studio fused with a classic amber-phosphor workstation. Distinct from Claude (which is flat warm charcoal) and ChatGPT (which is stark cool gray), yet immediately familiar and relaxing for 8-hour workdays.
- **Dark Palette:**
  - App Background: `#131210` (deep sumi charcoal)
  - Elevated Surface / Cards / Composer: `#1C1A17`
  - Subtle Borders: `rgba(255, 245, 230, 0.08)`
  - Primary Text: `#F2EDE4` (warm ivory — zero harsh blue glare)
  - Muted Text: `#9A9286`
  - Primary Accent (Docs / Brand): `#E06C4A` (vermilion-terracotta)
  - Secondary Accents (Studio Cursors): Slides `#E5A93C` (amber phosphor), Design `#9B7BF7` (iris), Browser `#4EB89B` (jade)
- **Light Palette ("Washi Paper"):**
  - App Background: `#F8F5EF` (warm rice paper)
  - Elevated Surface: `#FFFFFF`
  - Primary Text: `#1E1B18`
  - Accent: `#C95233` (hanko cinnabar)
- **Typography:**
  - Editorial Headings & Docs: `Newsreader` or `Source Serif 4`
  - UI & Body: `Inter` / `Plus Jakarta Sans` (with Japanese fallback `Noto Sans JP`)
  - Code, Tool Logs & ASCII Backdrop: `JetBrains Mono` / `IBM Plex Mono`

### Theme 2: **PC-98 Midnight** *(Subtle Retro-Computing Enthusiast)*
- **Vibe:** Deep indigo-slate (`#0F121A`) with soft mint-cyan (`#5EEAD4`) and warm gold (`#FBBF24`) accents, crisp 1px grid hairlines, and optional subtle scanline/dot-matrix texture on empty states.

### Theme 3: **Quiet Studio** *(Ultra-Clean Neutral Minimalist)*
- **Vibe:** Pure neutral graphite (`#161618`) and crisp snow white (`#FAFAFA`), single muted cobalt accent (`#3B82F6`), for users who want maximum neutrality with zero retro flair.

---

## 4. Contextual Reactive ASCII / Kana Background Engine (Full Spec)

This is the app's signature opt-in aesthetic feature: a **whisper-quiet, cursor-reactive ASCII & half-width Katakana artwork backdrop** that adapts to the window's exact aspect ratio and subtly reflects what the user is working on — without ever distracting from reading or writing.

### 4.1 Hard Usability Guardrails (Non-Negotiable)
1. **Opt-In / Effortlessly Toggleable:** Clearly presented as a fun visual toggle in the quick menu (On / Subtle / Off). Respects OS `prefers-reduced-motion` automatically.
2. **Ultra-Low Contrast Budget:** Base character opacity is strictly **3%–5%** (`rgba(242, 237, 228, 0.04)` in dark mode, `rgba(30, 27, 24, 0.045)` in light mode). Under cursor proximity, opacity rises gently to max **11%–14%** — never competing with foreground text!
3. **Smart Focus Masking:**
   - Visible primarily on the **Home Screen**, **Chat margins**, and **Empty States**.
   - Automatically uses a CSS/Canvas radial vignette mask so the center reading column (chat bubbles, composer, active Docs/Slides/Sheets pane) stays clean and unobstructed; artwork frames the periphery gracefully.
   - Automatically pauses rendering (`requestAnimationFrame` stopped) when the window is minimized, unfocused, or in Battery Saver mode (`< 1%` CPU idle).

### 4.2 Aspect-Ratio-Aware Grid & Cursor Physics
- **Canvas Renderer (`src/theme/AsciiBackdrop.tsx`):**
  - Renders to a single full-window `<canvas>` (`pointer-events: none`, `z-index: 0`) scaled cleanly for `devicePixelRatio`.
  - Computes dynamic grid dimensions `(cols, rows)` from the window's live width/height and monospace cell size (e.g., `10px × 18px`), updating cleanly on resize (debounced 120ms).
  - **Framing & Composition:** Places the AI-generated subject art (e.g., an owl at a typewriter, a steaming coffee cup, a mountain range, a spaceship) into an aesthetically balanced anchor zone (typically bottom-right or flanking margins on wide screens) and fills surrounding negative space with sparse, gentle ambient drift glyphs (`. · : ･ ｡ ｰ`).
- **Subtle Cursor Interaction (Spring-Damped, Never Nauseating):**
  - Tracks pointer `(mx, my)` globally via a passive `mousemove` listener.
  - Within a soft radius (`140px`) around the cursor:
    - Characters gain a soft luminance bloom (`+6%` opacity) and a tiny spring-damped displacement (`max 2.5px` gentle magnetic push) OR a subtle 1-frame glyph shimmer (temporarily cycling to a companion half-width katakana glyph `ｱ ｲ ｳ ｴ ｵ ｶ ｷ ｸ` before settling back into the illustration).
  - Zero jitter, zero neon flashing — feels like brushing your hand lightly over warm paper or a quiet phosphor screen.

### 4.3 On-the-Fly AI Subject Generation Pipeline
When the user starts a new conversation (after the first message) or switches to a substantially different topic, AND the user has **"Dynamic Topic Art"** enabled:

1. **Zero-Latency Built-In Starter Library:** Ships with 12 handcrafted, high-taste ASCII/Kana scenes (`default_desk`, `writing_owl`, `research_books`, `data_charts`, `coding_bonsai`, `travel_train`, `music_wave`, `design_compass`, etc.) so the backdrop is instant and works offline.
2. **Async Background AI Generation:**
   - Fires a tiny, low-cost background request (using the user's cheapest enabled fast model, or the active model if only one is enabled, max `350` output tokens, silent failure if offline/rate-limited).
   - **System Prompt Contract:** Instructs the model to return a strict JSON object:
     ```json
     {
       "subject": "Owl typing on a vintage typewriter",
       "style": "ascii_kana",
       "anchor": "bottom-right",
       "lines": [
         "   /\\_/\\   ",
         "  ( o.o )  ",
         "  />[==]<\\ ",
         "  |______| "
       ]
     }
     ```
     *(Constrained to a target width/height computed from the current window aspect ratio, e.g., `32×16` on standard windows or `48×22` on ultrawide, using clean box-drawing, ASCII, and optional half-width Katakana accents).*
   - **Validation & Caching:** Rust validates line lengths/bounds and caches the artwork per conversation ID in SQLite so reopening a chat restores its exact scene instantly with **zero repeat API calls**.
   - **Wave Cross-Fade Transition:** When new art arrives, characters transition smoothly across the grid in a diagonal 600ms wave dissolve (briefly scrambling through subtle katakana/dot glyphs into the new scene).
