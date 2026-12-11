# Kotoba

[![License: AGPL v3](https://img.shields.io/badge/License-AGPL%20v3-blue.svg)](LICENSE)
[![Downloads](https://img.shields.io/github/downloads/killianmiles27/Kotoba/total)](https://github.com/killianmiles27/Kotoba/releases)

**[⬇ Download the latest release](https://github.com/killianmiles27/Kotoba/releases/latest)** — installers for Windows, macOS, and Linux are published on the [Releases page](https://github.com/killianmiles27/Kotoba/releases). See the [changelog](CHANGELOG.md) for what changed in each version.

Kotoba is a fast, local-first desktop AI workspace built with **Tauri v2, Rust, and React**. Chat, research, and create documents, slides, spreadsheets, designs, whiteboards, and PDFs in one app — with a private built-in local AI, or with the cloud provider of your choice. No account is required to use the built-in local AI or a local Ollama server.

![Kotoba home screen](docs/img/home-1280.png)

## What you can do

- **Built-in Local AI (private & offline):** One-click setup of a Qwen 4 model on a pinned, checksum-verified local runtime. Kotoba picks a preset for your graphics card, resumes interrupted downloads, shows the exact download size before it starts, and puts the engine to sleep after five idle minutes to free VRAM. See [Platform & hardware](#platform--hardware) for eligibility.
- **Bring your own provider:** Sign in with ChatGPT or add Anthropic Claude, OpenRouter, Ollama, OpenCode Go, Mistral, or any OpenAI-compatible server with your own API key.
- **Six studios:** Docs (`.docx`, `.pdf`, `.md`), Slides (`.pptx`, `.pdf`), Sheets (`.xlsx`, `.csv`, `.pdf`), Design (`.html`, `.svg`), Whiteboard, and PDF Studio — all in split-pane workspaces you can edit alongside the AI.
- **Local web research & Live Browser:** Built-in keyless multi-engine web search (with arXiv, PubMed, and JSON API extraction) plus an in-app Live Browser with human-takeover support *(interactive live-browser automation & screenshots are currently Windows-only; macOS/Linux use headless page extraction)*.
- **Project Knowledge & hybrid search:** Drop PDFs, docs, or connect a project folder for local hybrid FTS5 + vector retrieval.
- **Tools, Plan Mode & automatic quality review:** Run Python/JavaScript locally for calculations (with working-directory scoping and scrubbed environment variables — not an OS container), connect MCP servers, use Plan Mode, and get an automatic review pass on generated docs and decks.
- **Themes & personality:** Switch between dark/light modes and built-in themes — including **Pinewood · Bandit** with an animated pixel raccoon pet — or import/create `.kotoba-theme.json` themes.

## Platform & hardware

| | Details |
|---|---|
| **App** | Windows, macOS (Apple silicon and Intel), and Linux installers on the [Releases page](https://github.com/killianmiles27/Kotoba/releases) |
| **Built-in Local AI** | Windows x64 with a compatible NVIDIA GPU only (see below). On other platforms — or without a qualifying GPU — use Ollama or a cloud provider. |
| **Live Browser automation** | Windows only; macOS/Linux use headless page extraction |

### Built-in Local AI requirements

- **Eligibility baseline: 8 GB of GPU memory** — an NVIDIA graphics card with at least ~8 GB (7,800 MiB as reported by `nvidia-smi`), a current NVIDIA driver (Kotoba checks the minimum for the runtime it selects and tells you if yours is too old), and enough free disk for a multi-gigabyte one-time model download.
- **Qualifying modes scale with your card.** Kotoba selects the highest preset your VRAM supports:

  | GPU memory | Preset | Context window |
  |---|---|---|
  | ~8 GB | Compact | 32,768 tokens |
  | ~10 GB | Compact | 65,536 tokens |
  | ~12 GB | Balanced | 131,072 tokens |
  | ~16 GB | Fast | 262,144 tokens |

## Privacy & network access

Kotoba stores your chats, projects, memories, and documents locally in a SQLite database on your machine, and keeps API keys in your OS keyring (Windows Credential Manager / macOS Keychain / Linux Secret Service).

- **With Built-in Local AI or an Ollama server on your computer:** Inference runs on your computer. The built-in engine listens only on loopback.
- **With cloud providers or a remote server:** Kotoba sends credentials for authentication and sends prompts and context for processing. Review your provider's privacy policy before sending sensitive data.
- **Outbound tools:** When you use web search, URL reading, the Live Browser, external MCP servers, model downloads, or update checks, Kotoba makes outbound requests to those destinations.

Please read [SECURITY.md](SECURITY.md) for the full picture, including the shipped limitations of the current build (database encryption, sandboxing, and update verification).

## Download & updates

Download the latest stable installer for your platform from **[GitHub Releases](https://github.com/killianmiles27/Kotoba/releases/latest)**. For the first upgrade to v1.0.2, download the installer directly. Kotoba v1.0.2 and later verify publisher signatures before launching updates. See the [changelog](CHANGELOG.md) for release highlights.

## Build from source

Install Node.js 22+ (CI uses 24), Rust, and the [Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform. Then run:

```sh
npm ci
npm run tauri dev
```

For a production bundle, run `npm run tauri build`. See [CONTRIBUTING.md](CONTRIBUTING.md) for the checks CI runs and contribution guidelines. Optional developer QA and performance scripts live in `scripts/` (not required for building or running the app).

## Documentation

| Document | What it covers |
|---|---|
| [DESIGN.md](DESIGN.md) · [PRODUCT.md](PRODUCT.md) | Current art direction, theming tokens, and product definition |
| [docs/](docs/README.md) | Reference notes (engineering spec, QA harness, licensing research), historical design documents, and archived plans |
| [SECURITY.md](SECURITY.md) · [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) | Security policy, supported versions, and third-party attributions |
| [CONTRIBUTING.md](CONTRIBUTING.md) · [CHANGELOG.md](CHANGELOG.md) | Development setup, required checks, and release history |

## License

Kotoba is free and open-source software licensed under the [GNU Affero General Public License v3.0 (AGPL-3.0-only)](LICENSE). You are free to use, study, share, and modify Kotoba; any redistributed or network-hosted derivative work must also be released under AGPL-3.0 with its full source code. Third-party components are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
