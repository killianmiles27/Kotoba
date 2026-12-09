---
version: 1
slug: "src-app-tsx"
primary_target: "src/App.tsx"
related_targets:
  - "src/theme/builtinThemes.ts"
  - "src/app/HomeView.tsx"
  - "src/app/Sidebar.tsx"
  - "src/app/Titlebar.tsx"
---

# Kotoba Workspace Shell (`src/App.tsx`)

- **Mode:** Operate
- **Scope:** Full desktop workspace shell — left binder rail, frameless titlebar, milk-acetate workbench sheet, stepped fore-edge studio tab rail, home desk, chat thread, split-pane studios, settings, and onboarding.

## Direction contract

- **THESIS:** Replace the warm-cream Claude-like chatbot shell with an iconic, tactile **Acetate Tab Binder** workbench: a crisp frosted-white (or deep carbon-slate in dark mode) work sheet framed by the active studio's vibrant divider edge, anchored by a stepped color-coded studio tab rail along the right fore-edge.
- **OWN-WORLD:** Milk-acetate reading sheets (`#FFFFFF` / `#F7F9FC` light; `#14171F` / `#1B202B` dark) with crisp `1px` ink hairlines (`#D5DCE6` light; `#283040` dark) and a 7-hue studio divider wheel — Chat Ultramarine (`#2563EB`), Docs Teal (`#0D9488`), Slides Chrome Amber (`#E5B526`), Sheets Grass (`#16A34A`), Design Violet (`#7C3AED`), Whiteboard Sienna (`#8A4E2F`), and Live Browser Oxide Orange (`#EA580C`). `Hanken Grotesk` UI + `Source Serif 4` Docs prose + `JetBrains Mono` keycaps/telemetry.
- **STORY:** A user opens Kotoba, immediately feels the delight and clarity of a physical tabbed studio binder, sees their Local AI (Qwen 4) or BYOK cloud status in one glance, and flips between Chat, Docs, Slides, Sheets, Design, Whiteboard, and Live Browser via the stepped right-edge tabs or keyboard shortcuts (`Alt+1..6`).
- **FIRST VIEWPORT:** Left 244px translucent binder rail (Kotoba punched-ring emblem, `+ New session`, Workspace nav, Projects, Recent Leaves, Local AI status pill). Center crisp milk-acetate work sheet (frameless titlebar with active studio tag + keycap hints, clean workspace heading, tactile composer with keycap tool chips and active-studio primary button, 3 real-content studio cards). Right 44px stepped fore-edge colored studio tab rail with the active studio tab seamlessly extending into the work sheet.
- **FORM:** Acetate Tab Binder (`rw-manual-acetate-tab-board`, competitive challenger chosen in Round 2), `seed:486678741dd1514e`.
- **FINISH:** unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance
