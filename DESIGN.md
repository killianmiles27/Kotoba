# Apsis Design System — Orbital Void & ASCII Saturn

## Visual Identity
Apsis inhabits an **abyssal deep-space ASCII orbital world** directly inspired by the user's ASCII Saturn reference wallpaper:
- **Live 3D ASCII Saturn Engine (`src/theme/SaturnAsciiCanvas.tsx`):** A real-time 3D-projected Saturn sphere and tilted planetary ring (including Cassini Division gap and planet shadow) rendered in crisp monospace ASCII strata (`. : - = + * # % @`), ramping from deep cobalt (`#4272E0`) through stratosphere blue (`#5898F4`) to glacial cyan (`#68C2F8`) with rare prismatic ring glints (`#B982F6` ion violet, `#5CE5A8` aurora mint, `#76DEFF` ice cyan). Subtle rotation speeds up and shimmers along the ring while AI is streaming.
- **Translucent Obsidian Panes (`.ap-glass`):** `rgba(11, 14, 27, 0.84)` with `backdrop-filter: blur(12px)` and crisp `1px solid #1C2440` / `#2F3E6B` hairlines so the ASCII Saturn breathes behind Home and active Chat threads while keeping text contrast > 12:1.
- **Docs Studio Light Paper Toggle:** Full Dark Void everywhere by default, with a one-click `Light paper` / `Void page` toggle in the docked Docs formatting ribbon (`.ap-doc-paper`).

## Color Tokens (`src/index.css`)

| Token | Value (Void Default) | Role |
| :--- | :--- | :--- |
| `--bg` | `#07070E` | Abyssal space void canvas |
| `--rail-bg` | `#080912` | Full-height left navigation rail |
| `--surface` | `rgba(11, 14, 27, 0.84)` | Translucent glass composer, launcher, folios |
| `--surface-solid` | `#0D1020` | Solid menus, dialogs, document sheet |
| `--border` | `#1C2440` | Structural hairline border |
| `--border-strong` | `#2F3E6B` | Composer rim, focusable cards, modals |
| `--ink` | `#ECF2FF` | Primary reading ink |
| `--ink-secondary` | `#A8B9DC` | Secondary controls and labels |
| `--muted` | `#7688B0` | Metadata, timestamps, placeholders |
| `--accent` | `#64B8FF` | Stratosphere cobalt-cyan links and active icons |
| `--accent-btn` | `#4F86F7` | Primary CTA fill (`--accent-btn-ink: #060913`) |
| `--presence` | `#B982F6` | Prismatic ion-violet live AI presence & active dictation |
| `--presence-cyan` | `#67D5F7` | Orbital apsis glint & Design accent |
| `--presence-mint` | `#5CE5A8` | Connected status & Sheets/Browser accent |

## Typography (`index.html`, `src/index.css`)
- **UI & Headings (`--font-ui`):** `Golos Text`, `Segoe UI Variable Text`, `Noto Sans JP`, sans-serif.
- **Docs Studio Prose (`--font-serif`):** `Literata`, Georgia, serif.
- **ASCII Engine, Telemetry & Code (`--font-mono`):** `JetBrains Mono`, `Cascadia Mono`, Consolas, monospace.
