---
platform: web
---

# Kotoba

## What it is
Kotoba is a fast, local-first desktop AI cowork workbench built with Tauri v2 (Rust + React/TypeScript). It pairs a built-in private offline AI engine (PolyStrata + Qwen 4) and multi-provider BYOK cloud models (OpenRouter, Anthropic, ChatGPT OAuth, Mistral, OpenCode Go, Command Code, Ollama, and OpenAI-compatible APIs) with six collaborative studios — Chat, Docs, Slides, Sheets, Design, and Whiteboard — plus a watchable in-app Live Browser.

## Visual & brand identity
**Acetate Tab Binder** — inspired by tactile boxed-software reference manuals and modern desktop stationery craft. Every studio owns one vibrant divider hue from a 7-color studio wheel (Ultramarine Chat, Teal Docs, Chrome Amber Slides, Grass Sheets, Violet Design, Sienna Whiteboard, Oxide Orange Live Browser). A stepped colored tab rail runs along the right fore-edge of the workspace while the active work sheet stays crisp, high-contrast, and calm in both Daylight Milk-Acetate and Night Slate modes. Unmistakably distinct from Claude's warm cream/terracotta and ChatGPT's sterile monochrome.

## Constraints
- Desktop-first Tauri v2 shell (frameless drag titlebar + flush Windows caption buttons).
- Full Light (Daylight Milk-Acetate) and Dark (Night Slate) parity with >= 4.5:1 text contrast, `prefers-reduced-motion` support, and `forced-colors` compliance.
- All existing Tauri IPC commands, Zustand store actions, and `data-testid` hooks preserved.
