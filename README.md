# Kotoba

[![License: AGPL v3](https://img.shields.io/badge/License-AGPL%20v3-blue.svg)](LICENSE)
[![Downloads](https://img.shields.io/github/downloads/killianmiles27/Kotoba/total)](https://github.com/killianmiles27/Kotoba/releases)

**[Download the latest release](https://github.com/killianmiles27/Kotoba/releases/latest)** — installers for Windows, macOS, and Linux are on the [Releases page](https://github.com/killianmiles27/Kotoba/releases). See the [changelog](CHANGELOG.md) for what changed in each version.

Kotoba is a local-first desktop AI workspace for Windows, macOS, and Linux, built with **Tauri v2, Rust, and React**. Use it to chat, research the web, and create and edit documents, slides, spreadsheets, designs, whiteboards, and PDFs. Inference can run locally with the built-in AI or a local Ollama server — no account required — or through a cloud provider you configure.

![Kotoba home screen](docs/img/home-1280.png)

## What you can do

- **Built-in local AI:** Optional one-click setup of a Qwen 4 model on a pinned, checksum-verified runtime. Kotoba selects a preset for your GPU, shows the download size before you start, resumes interrupted downloads, and puts the engine to sleep after five idle minutes to free GPU memory. See [Platform & hardware](#platform--hardware) for system requirements.
- **Bring your own provider:** Sign in with ChatGPT or add Anthropic Claude, OpenRouter, Ollama, OpenCode Go, Mistral, or any OpenAI-compatible server with your own API key.
- **Six studios:** Docs (`.docx`, `.pdf`, `.md`), Slides (`.pptx`, `.pdf`), Sheets (`.xlsx`, `.csv`, `.pdf`), Design (`.html`, `.svg`), Whiteboard, and PDF Studio. Each opens beside the chat so you can edit work alongside the AI.
- **Web research and Live Browser:** Built-in web search that needs no API key, including arXiv, PubMed, and JSON API sources, plus an in-app browser you can take over manually. Interactive browser automation and screenshots are currently Windows-only; on macOS and Linux, pages use headless extraction.
- **Project Knowledge:** Add PDFs and documents, or connect a project folder, to search their contents locally using keywords and text similarity.
- **Tools and Plan Mode:** Run Python and JavaScript locally, connect MCP servers, plan multi-step work before it runs, and get an automatic review of generated documents and decks. Local code uses a restricted environment with timeouts and output limits, runs with your user permissions, and is not an OS sandbox — only run code you trust.
- **Themes:** Switch between light and dark modes and built-in themes, including **Pinewood · Bandit** with an animated pixel raccoon pet, or import or create a `.kotoba-theme.json` theme.

## Platform & hardware

| | Details |
|---|---|
| **App** | Windows, macOS (Apple silicon and Intel), and Linux installers on the [Releases page](https://github.com/killianmiles27/Kotoba/releases) |
| **Built-in Local AI** | Windows x64 with a compatible NVIDIA GPU only (see below). On other platforms — or without a qualifying GPU — use Ollama or a cloud provider. |
| **Live Browser automation** | Windows only; macOS/Linux use headless page extraction |

### Built-in Local AI requirements

- **Baseline: 8 GB of GPU memory** — an NVIDIA graphics card with at least ~8 GB (7,800 MiB as reported by `nvidia-smi`), a current NVIDIA driver (Kotoba checks the version required by the selected runtime and reports if yours is too old), and enough free disk for a one-time, multi-gigabyte model download.
- **Presets scale with GPU memory.** Kotoba selects the highest preset your GPU supports:

  | GPU memory | Preset | Context window |
  |---|---|---|
  | ~8 GB | Compact | 32,768 tokens |
  | ~10 GB | Compact | 65,536 tokens |
  | ~12 GB | Balanced | 131,072 tokens |
  | ~16 GB | Fast | 262,144 tokens |

## Privacy & network access

Kotoba stores your chats, projects, memories, and documents in a local SQLite database on your computer, and API keys in your operating system keyring (Windows Credential Manager / macOS Keychain / Linux Secret Service).

- **With Built-in Local AI or an Ollama server on your computer:** inference runs on your computer; the built-in engine listens only on loopback (127.0.0.1).
- **With cloud providers or a remote server:** Kotoba sends credentials for authentication and sends prompts and context for processing. Review your provider's privacy policy before sending sensitive data.
- **Outbound tools:** When you use web search, URL reading, the Live Browser, external MCP servers, model downloads, or update checks, Kotoba makes requests to those destinations.

See [SECURITY.md](SECURITY.md) for details, including current limitations on database encryption, sandboxing, and update verification.

## Download & updates

Download the latest stable installer for your platform from **[GitHub Releases](https://github.com/killianmiles27/Kotoba/releases/latest)**. For the first upgrade to v1.0.2, download the installer directly. Kotoba v1.0.2 and later verify publisher signatures before launching updates. See the [changelog](CHANGELOG.md) for release highlights.

## Build from source

Install Node.js 22+ (CI uses 24), Rust, and the [Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform. Then run:

```sh
npm ci
npm run tauri dev
```

For a production bundle, run `npm run tauri build`. See [CONTRIBUTING.md](CONTRIBUTING.md) for the checks maintainers run and contribution guidelines, and the [Developer guide](docs/README.md) for project structure and UI testing.

## Documentation

| Document | What it covers |
|---|---|
| [Developer guide](docs/README.md) | Project structure and UI testing |
| [SECURITY.md](SECURITY.md) · [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) | Security policy, supported versions, and third-party attributions |
| [CONTRIBUTING.md](CONTRIBUTING.md) · [CHANGELOG.md](CHANGELOG.md) | Development setup, required checks, and release history |

## License

Kotoba is free and open-source software under the [GNU Affero General Public License v3.0 (AGPL-3.0-only)](LICENSE). You may use, study, share, and modify Kotoba; redistributed or network-hosted derivatives must also be released under AGPL-3.0 with their full source code. Third-party components are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
