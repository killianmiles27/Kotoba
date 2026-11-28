---
platform: web
---

# Apsis

## What it is
Apsis is a lightweight, local-first BYOK desktop AI cowork application built with Tauri v2 (Rust + React/TypeScript). It pairs multi-provider chat (OpenRouter, Anthropic, ChatGPT OAuth, Mistral, OpenCode Go, Command Code, Ollama, Strata, and OpenAI-compatible APIs) with five collaborative studios — Docs, Slides, Sheets, Design, and Whiteboard — plus a watchable in-app Live Browser.

## Visual & brand identity
Inspired by deep-space ASCII orbital art (a 3D-projected cobalt-to-cyan ASCII Saturn with prismatic ring glints on an abyssal `#07070E` void). The live 3D ASCII Saturn breathes behind both the Home Desk and active chat threads, paired with translucent obsidian glass panes, crisp cobalt-slate hairlines, and an optional Light Paper page mode inside Docs Studio.

## Constraints
- Desktop-first Tauri v2 shell (frameless drag titlebar + flush Windows caption buttons).
- Full Dark Void default with high-contrast legibility (>= 4.5:1 text) over the live ASCII backdrop, `prefers-reduced-motion` support, and `forced-colors` compliance.
- All existing Tauri IPC commands, Zustand store actions, and `data-testid` hooks preserved.
