---
world: rw-manual-acetate-tab-board
seed: seed:486678741dd1514e
status: approved-guide
---

# Kotoba — Unified Art Style, Theming & Product Guide

## 1. Brand North Star
Kotoba is not a single-box chatbot wrapper — it is a **tactile, local-first AI studio binder**.
- **Anti-references:** Never copy Claude Desktop (warm cream/parchment `#F5F4EF` + serif greeting + terracotta) or ChatGPT Desktop (pure black/white monochrome + sterile gray pills).
- **Emotional register:** Crisp, joyful, tactile, and unmistakably professional — like opening a beautifully engineered studio reference binder where every tool has its own physical tab and your writing sheet stays calm and distraction-free.

## 2. The 7-Hue Studio Section Wheel
Each studio owns one signature divider hue. Only the **active** studio's hue frames the binder edge and powers primary actions on screen; inactive tabs sit quietly on the stepped right fore-edge rail.

| Studio | Tab Label | Hue Name | Light Accent | Dark Accent | Surface Tint (Light) |
|---|---|---|---|---|---|
| Chat | `CHAT` | Ultramarine | `#2563EB` | `#4F83FF` | `#EFF6FF` |
| Docs | `DOCS` | Teal | `#0D9488` | `#2DD4BF` | `#F0FDFA` |
| Slides | `SLIDES` | Chrome Amber | `#D99B06` | `#F5C443` | `#FFFBEB` |
| Sheets | `SHEETS` | Grass | `#16A34A` | `#4ADE80` | `#F0FDF4` |
| Design | `DESIGN` | Violet | `#7C3AED` | `#A78BFA` | `#F5F3FF` |
| Whiteboard | `BOARD` | Sienna | `#8A4E2F` | `#D98E64` | `#FDF4EF` |
| Live Browser | `BROWSER` | Oxide Orange | `#EA580C` | `#FB923C` | `#FFF7ED` |

## 3. Core Surface & Ink Tokens (Light & Dark Parity)

### Daylight Milk-Acetate (Light Default)
- **Binder Board Frame (`--board-bg`):** Active studio hue (`#2563EB` on Chat) at full saturation (thin 10–14px perimeter frame on wide desktop; subtle 3px top accent bar on narrow viewports `< 768px`).
- **Frosted Rail (`--rail-bg`):** `rgba(255, 255, 255, 0.92)` (`#F8FAFC` solid fallback)
- **Active Work Sheet (`--surface`):** `#FFFFFF`
- **Secondary Surface (`--surface-2`):** `#F4F6FA`
- **Primary Ink (`--ink`):** `#111827` (contrast > 15:1)
- **Secondary Ink (`--ink-secondary`):** `#475569` (contrast > 6.5:1)
- **Muted Ink (`--muted`):** `#64748B` (contrast >= 4.6:1)
- **Hairline Border (`--border`):** `#DCE2EC` (`--border-strong`: `#BFC9D9`)

### Night Slate Binder (Dark Mode)
- **Binder Board Frame (`--board-bg`):** Deep studio-tinted midnight enamel (e.g. Chat `#0F1F42`, Docs `#0B2826`, Browser `#2D170B`) so the dark window feels rich and cohesive without eye strain.
- **Frosted Rail (`--rail-bg`):** `#11151E`
- **Active Work Sheet (`--surface`):** `#161B26`
- **Secondary Surface (`--surface-2`):** `#1E2534`
- **Primary Ink (`--ink`):** `#F1F5F9` (contrast > 14:1)
- **Secondary Ink (`--ink-secondary`):** `#B6C2D4` (contrast > 8:1)
- **Muted Ink (`--muted`):** `#8795AA` (contrast >= 4.8:1)
- **Hairline Border (`--border`):** `#273042` (`--border-strong`: `#3B4861`)

## 4. Typography System
- **UI & Headings (`--font-ui`):** `"Hanken Grotesk", "Golos Text", "Segoe UI Variable Text", system-ui, sans-serif` — geometric-humanist clarity, tight `-0.025em` display tracking.
- **Long-form Docs Prose (`--font-serif`):** `"Source Serif 4", "Literata", Georgia, serif` — used inside Docs Studio sheets and long-form reading, never as a decorative chatbot greeting.
- **Keycaps, Model Telemetry & Code (`--font-mono`):** `"JetBrains Mono", "Cascadia Mono", Consolas, monospace` with `font-variant-numeric: tabular-nums`.

## 5. Signature Components & Interaction Grammar
1. **Stepped Fore-Edge Studio Tab Rail:** Fixed right-edge vertical tab strip (`36–44px` wide on desktop; collapses to a clean color-coded horizontal tab bar below `900px`). The active tab extends seamlessly into the work sheet with the sheet's background and the active studio's ink color.
2. **Tactile Keycap Chips:** Keyboard shortcuts (`⌘K`, `Ctrl N`, `Alt 1–6`) and composer mode toggles (`Deep Research`, `Plan`, `+ Attach`) use crisp `1px` borders with a subtle `2px` bottom edge (`border-bottom-width: 2px`) that depresses cleanly on `:active`.
3. **Punched-Ring Brand Emblem:** Clean geometric Kotoba mark with a circular punched-binder motif tinted by the active studio hue.
4. **Honest Local AI Status Dock:** Anchored at the bottom of the left rail showing real engine state (Offline Ready green dot, Downloading progress bar, or Cloud BYOK provider name) with zero marketing fluff.
5. **Snappy Motion (`90–140ms`):** Crisp mechanical tab-flip transitions (`cubic-bezier(0.2, 0.9, 0.3, 1)`), respecting `prefers-reduced-motion: reduce`.

## 6. Accessibility & Browser Polish
- Custom text selection tinted from the active studio hue (`rgba(37, 99, 235, 0.18)`).
- Visible `2px` focus rings in `--accent` with `2px` offset on every interactive control.
- Zero reliance on color alone: every studio tab and status badge carries an explicit text label and icon.
