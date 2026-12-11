> **Historical reference.** This licensing blueprint is retained from the project's early research phase. The current attribution ledger is [`THIRD_PARTY_NOTICES.md`](../../THIRD_PARTY_NOTICES.md) at the repository root, and Kotoba is licensed under AGPL-3.0-only (see [`LICENSE`](../../LICENSE)).

# Open-Source Research & Licensing Blueprint

This document audits every reference repository and core library considered for this project, verifying **licenses**, **what to borrow or adapt**, **what to avoid**, and **attribution rules** so the final application can be released cleanly under a permissive license (MIT or Apache-2.0) with zero legal risk.

---

## 1. Audit of Reference Repositories

| Repository | License | Safe to Borrow Code? | Architecture / Tech | What We Borrow / Adapt | What to Avoid |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **[thesysdev/open-intelligent-ui](https://github.com/thesysdev/open-intelligent-ui)** *(OpenUI)* | **MIT** | **YES** (Direct npm package or adapted code) | TypeScript / React declarative Generative UI runtime (`OpenUI Lang`) | **Direct integration:** Use OpenUI's typed schema & streaming component compiler so LLMs emit interactive charts, maps, sortable tables, cards, and stateful widgets inline in chat without iframes or extra round-trips. | Don't force OpenUI Lang on weak local models — pair with a simple JSON `render_widget` fallback. |
| **[iOfficeAI/OfficeCLI](https://github.com/iOfficeAI/OfficeCLI)** | **Apache-2.0** | **YES** (Bundle binary or invoke as sidecar/MCP) | Self-contained C#/.NET single binary (zero MS Office/LibreOffice deps) | **Direct sidecar engine:** 3-tier OOXML DOM editing for `.docx`, `.xlsx`, `.pptx`; Resident Mode for fast multi-step edits; built-in MCP server; and **`officecli watch` HTML/SVG/PNG render loop** so our agent visually verifies documents/slides before delivering them. | Don't embed the whole .NET runtime inside the Rust binary — ship as a tiny optional/bundled sidecar executable invoked over stdio/MCP. |
| **[genspark-ai/genoffice](https://github.com/genspark-ai/genoffice)** | **Apache-2.0** | **YES** (Study & adapt patterns/engines) | Electron + byte-preserving `.docx`/`.xlsx`/`.pptx`/`.pdf` engines + CLI/MCP | **Patterns & engine ideas:** Byte-preserving block-level XML editing (untouched styles/headers stay intact), Word-style inline AI co-editing & tracked-changes diff UX, and PDF contextual Q&A reader patterns. | Do **not** copy its Electron shell — keep our lightweight Tauri v2 shell. |
| **[NousResearch/hermes-agent](https://github.com/NousResearch/hermes-agent)** | **MIT** | **YES** (Rewrite patterns cleanly in Rust) | Python/TS autonomous agent, SQLite FTS5 memory, self-improving skills | **Architecture patterns:** SQLite FTS5 cross-session recall, periodic agent-curated memory summaries, user preference modeling, and clean separation between Core Agent Loop and installable Plugins/Skills. | Skip its MLOps/RL trajectory training & 20+ IM gateways (keep desktop app focused for everyday users). |
| **[eigent-ai/eigent](https://github.com/eigent-ai/eigent)** | **Apache-2.0** | **YES** (Adapt UX & workflow patterns) | CAMEL-AI multi-agent desktop cowork app | **UX & data model:** `Space (Project) -> Session -> Task` hierarchy, Human-in-the-Loop approval prompts for risky actions, and scheduled recurring workflows. | Don't pull in Python/CAMEL-AI runtime — keep the agent loop native in Rust. |
| **[iOfficeAI/AionUi](https://github.com/iOfficeAI/AionUi)** | **Apache-2.0** | **YES** (Adapt preview panel & SQLite patterns) | Electron + React + SQLite + MCP/ACP | **UX patterns:** Local-first SQLite state design, unified multi-format preview panel (PDF, Markdown, HTML, Office, code diffs), and clean MCP tool governance. | Skip Electron and multi-CLI terminal-wrapper complexity (our users are non-technical). |
| **[different-ai/openwork](https://github.com/different-ai/openwork)** | **MIT** (core root) / **Proprietary EE** (`/ee`) | **MIT core ONLY** (NEVER touch `/ee`) | Node/TS MCP Server Hub | **Architecture idea:** Centralized local MCP Server Hub with simple toggleable plugin UX and shared workspace permissions. | **STRICTLY AVOID** anything inside `/ee` (Enterprise Edition license) and avoid MySQL (use embedded SQLite). |
| **[netease-youdao/LobsterAI](https://github.com/netease-youdao/LobsterAI)** | **MIT** | **YES** (Adapt isolation concepts) | Electron + React + Python | **Security pattern:** Strict privilege boundary between UI renderer and OS-level execution, plus optional sandboxed execution for agent scripts. | Skip Electron, Python dependency, and DingTalk/WeChat/Feishu IM bridges. |
| **[CherryHQ/cherry-studio](https://github.com/CherryHQ/cherry-studio)** | **AGPL-3.0** | **NO — DO NOT COPY CODE** | Electron + React + TypeScript | **Clean-room inspiration ONLY:** Study its UX for provider preset icons, model capability badges (vision/reasoning/tools), and model enable/disable toggles — implement 100% from scratch in Rust/TS. | **ZERO code copying.** AGPL-3.0 is strong copyleft and incompatible with a permissive MIT/Apache-2.0 app. |
| **CopilotKit / AG-UI** | **MIT** | **YES** (Protocol inspiration) | AG-UI Event Protocol | **Protocol inspiration:** Clean typed event streaming (`TEXT_DELTA`, `TOOL_CALL_START`, `STATE_DELTA`, `CURSOR_MOVE`) between Rust backend and React frontend over Tauri Events. | Don't require a Node backend server — emit equivalent events directly from Rust Tauri IPC. |

---

## 2. Core Frontend & Rust Libraries License Safety Check

| Component | Recommended Library | License | Why Chosen (and What Was Rejected) |
| :--- | :--- | :--- | :--- |
| **Docs Editor** | **TipTap Core + ProseMirror + Yjs** | **MIT** | Fully open-source core; we build our own lightweight AI caret presence & comment-thread extension on top of TipTap + Yjs instead of paying for Tiptap Pro. |
| **Spreadsheets** | **FortuneSheet** *(primary)* or **Univer Core** *(optional)* | **MIT** / **Apache-2.0** | FortuneSheet is 100% MIT with zero "Pro" paywalls. Univer Core is Apache-2.0 (very polished canvas renderer), but its official XLSX import/export bridge is commercial — pairing FortuneSheet or Univer Core with **OfficeCLI (Apache-2.0)** gives us 100% free native `.xlsx` round-trip! |
| **Whiteboard** | **Excalidraw (`@excalidraw/excalidraw`)** | **MIT** | **Rejected `tldraw`**: tldraw SDK 4.0 uses a restrictive commercial license with mandatory watermarks in production. Excalidraw's npm package is pure MIT, beloved by non-technical users, and easy for LLMs to generate via JSON/Mermaid. |
| **Design / Infographics** | **HTML/CSS/SVG Artboards + Konva (`react-konva`)** | **MIT** | HTML/CSS/SVG makes LLM-generated infographics look genuinely designed (like Claude Design), while Konva provides smooth zoom/pan/selection handles when needed. |
| **Slides** | **HTML/CSS/SVG Engine + OfficeCLI / `pptxgenjs`** | **MIT / Apache-2.0** | Matches how Claude Slides achieves studio-quality layouts while exporting real `.pptx` files. |
| **Charts / Maps / Diagrams** | **Recharts + Leaflet + Mermaid** | **MIT / BSD-2-Clause** | Lightweight, battle-tested, zero license friction, natively themed to our CSS variables. |
| **Local Audio / STT** | **`cpal` + `rubato` + `whisper-rs`** | **Apache-2.0 / MIT** | Zero Python, zero external FFmpeg requirement for basic mic capture, fast native Windows WASAPI support. |
| **MCP Client** | **`rmcp` (Official Rust MCP SDK)** | **MIT** | Native async Rust Tokio MCP client — no Node.js sidecar needed to talk to MCP servers. |

---

## 3. Attribution Checklist (`THIRD_PARTY_NOTICES.md`)

When the coding agent builds the repository, it **must** generate and maintain `THIRD_PARTY_NOTICES.md` in the repo root (and surface a clean **"Open Source Credits"** link in *Settings → About*) listing:
1. All MIT & Apache-2.0 dependencies with copyright notices and license text.
2. Explicit credit to **OfficeCLI (iOfficeAI)**, **OpenUI (Thesys)**, **Excalidraw**, **FortuneSheet**, **TipTap / ProseMirror / Yjs**, **Tauri**, **whisper.cpp / whisper-rs**, and architectural inspiration from **Hermes Agent**, **Eigent**, **GenOffice**, **AionUi**, **OpenWork**, and **LobsterAI**.
3. An automated CI check (`cargo deny check licenses` + `license-checker` on npm) that **fails the build** if any GPL/AGPL or commercial-only package accidentally enters the dependency tree.
