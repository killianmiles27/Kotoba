# Kotoba

[![License: AGPL v3](https://img.shields.io/badge/License-AGPL%20v3-blue.svg)](LICENSE)

Kotoba is a fast, local-first desktop AI workspace built with **Tauri v2, Rust, and React**. Use it with **Built-in Local AI** (100% private and offline on your GPU — no account or API key required) or bring your own AI provider (ChatGPT, Anthropic Claude, OpenRouter, Ollama, OpenCode Go, Mistral, or any OpenAI-compatible server).

## What you can do

- **Built-in Local AI (Windows x64 + compatible NVIDIA GPU with 8+ GB):** One-click setup for Qwen 4 Compact with Strata v0.2.29 (~24 GB). Kotoba picks a preset for your graphics card, resumes interrupted downloads, and updates existing Qwen installations alongside the app. Local AI wakes when you chat and sleeps after five idle minutes to free VRAM.
- **Six built-in studios:** Docs (`.docx`, `.pdf`, `.md`), Slides (`.pptx`, `.pdf`), Sheets (`.xlsx`, `.csv`, `.pdf`), Design (`.html`, `.svg`), Whiteboard, and **PDF Studio**.
- **Local web research & Live Browser:** Built-in keyless multi-engine web search (with arXiv, PubMed, and JSON API extraction) plus an in-app Live Browser with human-takeover support *(interactive live-browser automation & screenshots are currently Windows-only; macOS/Linux use headless page extraction)*.
- **Project Knowledge & hybrid search:** Drop PDFs, docs, or connect a project folder for local hybrid FTS5 + vector retrieval.
- **Tools, Plan Mode & automatic quality review:** Run Python/JavaScript locally for calculations (with working-directory scoping and scrubbed environment variables — not an OS container), connect MCP servers, use Plan Mode, and get an automatic Goldfish review pass on generated docs and decks.
- **Themes & personality:** Switch between dark/light modes and built-in themes — including **Pinewood · Bandit** with an animated pixel raccoon pet — or import/create `.kotoba-theme.json` themes.

## Privacy & Network Access

Kotoba stores your chats, projects, memories, and documents locally in SQLite on your machine, and keeps API keys in your OS keyring.

- **With Built-in Local AI or Ollama:** Inference stays 100% on your PC.
- **With cloud AI providers:** Prompts and context are sent to the provider you choose; review that provider's privacy policy before sending sensitive data.
- **Outbound tools:** When you use web search, URL reading, Live Browser, update checks, or external MCP servers, Kotoba makes outbound requests to those destinations.

## Download & Updates

Download the latest stable installer from [GitHub Releases](https://github.com/killianmiles27/Kotoba/releases).

## Getting started

1. Install and open Kotoba.
2. In the welcome screen, pick **Local AI (Private & Offline)** (Windows x64 with a compatible NVIDIA GPU and 8+ GB of VRAM), **Sign in with ChatGPT**, or another provider.
3. Start chatting, researching, or open Docs, Slides, Sheets, Design, Whiteboard, or PDF Studio.

## Build from source

Install Node.js, Rust, and the [Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform. Then run:

```sh
npm ci
npm run tauri dev
```

For a production bundle, run `npm run tauri build`. Optional developer QA and performance scripts live in `scripts/` (not required for building or running the app). See [CONTRIBUTING.md](CONTRIBUTING.md) for test commands and contribution guidelines.

## License

Kotoba is free and open-source software licensed under the [GNU Affero General Public License v3.0 (AGPL-3.0)](LICENSE). You are free to use, study, share, and modify Kotoba; any redistributed or network-hosted derivative work must also be released under AGPL-3.0 with its full source code.
