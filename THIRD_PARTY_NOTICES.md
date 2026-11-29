# Third-Party Notices — Kotoba

Kotoba is a permissive (MIT / Apache-2.0) application built on open-source
libraries. This file is the complete attribution ledger required by
`OPEN_SOURCE_BLUEPRINT.md` §3 and is up to date through the M5/M6
milestones (MCP plugin hub, editable memory, scheduler, voice
transcription IPC). It must be kept current as dependencies are added.

Copies of full license texts are distributed with each respective package.
Copyright notices below are summarized; authoritative texts live in the
packages themselves (`node_modules/<pkg>/LICENSE*`, `~/.cargo/registry/…`).
All dependencies are permissively licensed (MIT / Apache-2.0 / ISC / BSD);
no copyleft (GPL/AGPL) or commercial-only code is bundled.

## Applications & Platforms

- **Tauri** (MIT / Apache-2.0) — `tauri`, `tauri-build`, `@tauri-apps/api`,
  `@tauri-apps/cli`. Desktop shell + IPC. Copyright The Tauri Authors.
- **WebView2** (Microsoft) — pre-installed Chromium runtime used on Windows.

## Rust Backend (`src-tauri/`)

- **Tauri** (MIT / Apache-2.0) — `tauri` (with `unstable` multi-webview
  feature), `tauri-build`. Desktop shell, window chrome, IPC commands,
  and the native child WebView used by the watchable browser pane.
  Copyright The Tauri Authors.
- **Serde / serde_json** (MIT / Apache-2.0) — serialization for IPC and
  storage rows.
- **Tokio** (MIT) — async runtime (streaming, background ticker).
- **Rusqlite** (MIT) — SQLite bindings (`bundled`), including the FTS5
  virtual table and triggers used for cross-conversation memory search.
- **Keyring** (MIT / Apache-2.0) — OS credential-manager access
  (Windows Credential Manager / macOS Keychain / Secret Service).
- **Reqwest** (MIT / Apache-2.0) — HTTP/SSE client for all LLM provider
  adapters and the `/audio/transcriptions` STT request.
- **Axum** (MIT) — dev-only QA RPC HTTP server (`src-tauri/src/qa/`).
- **Zip** (MIT) — ZIP archive support (artifact export / packaging
  helpers), `deflate` feature without default compression features.
- **UUID** (MIT / Apache-2.0) — identifier generation.
- **Chrono** (MIT / Apache-2.0) — date/time.
- **Thiserror** (MIT / Apache-2.0) — error types.
- **Tracing / tracing-subscriber** (MIT) — logging.
- **Futures-util** (MIT / Apache-2.0) — stream combinators for SSE.
- **Async-trait** (MIT / Apache-2.0) — `LlmProvider` trait objects.
- **Tokio-util** (MIT) — `CancellationToken` for stream cancellation.
- **Base64** (MIT / Apache-2.0) — decoding recorded audio for STT.
- **SHA-2** (MIT / Apache-2.0) — hashing helpers.
- **Rand** (MIT / Apache-2.0) — random helpers.
- **URL** (MIT / Apache-2.0) — URL parsing.

## Frontend (`src/`)

- **React** (MIT) — `react`, `react-dom`, `@types/react`,
  `@types/react-dom`.
- **Vite** (MIT) — `vite`, `@vitejs/plugin-react`.
- **TypeScript** (Apache-2.0) — `typescript`.
- **Tailwind CSS** (MIT) — `tailwindcss`, `@tailwindcss/vite`.
- **Zustand** (MIT) — `zustand`. Application store (conversations,
  studios, memories, MCP servers, scheduled tasks, ASCII backdrop mode).
- **Framer Motion** (MIT) — `framer-motion`. Micro-animations and layout
  transitions.
- **Lucide** (ISC) — `lucide-react`. Icon library.
- **TipTap** (MIT) — `@tiptap/react`, `@tiptap/starter-kit`,
  `@tiptap/pm`, `@tiptap/extension-collaboration`,
  `@tiptap/extension-highlight`, `@tiptap/extension-placeholder`,
  `@tiptap/extension-underline`. Docs-studio rich-text editing.
- **ProseMirror** (MIT) — `prosemirror-*` (via `@tiptap/pm`). The editor
  core beneath TipTap.
- **Yjs** (MIT) — `yjs`. CRDT document state for live human + AI
  collaborative editing in the Docs studio.
- **Excalidraw** (MIT) — `@excalidraw/excalidraw`. Whiteboard & diagram
  engine. Copyright Excalidraw.
- **Recharts** (MIT) — `recharts`. Interactive charts for generative UI.
- **Mermaid** (MIT) — `mermaid`. Text-to-diagram rendering
  (whiteboard / inline diagrams).
- **KaTeX** (MIT) — `katex`, `rehype-katex`, `remark-math`. Math
  rendering in chat and documents.
- **React Markdown** (MIT) — `react-markdown`, `remark-gfm`. Markdown
  rendering in chat and documents.
- **Playwright Core** (Apache-2.0) — `playwright-core`, CDP QA harness
  only (`scripts/ui-qa.mjs`, `AGENT_UI_TESTING.md`); not shipped in the
  app bundle.

## Architectural Inspiration & Planned Engines

Per `OPEN_SOURCE_BLUEPRINT.md` §3, the following permissively licensed
projects are credited. Where no code is bundled, clean-room patterns
were reimplemented in Rust/TypeScript; where code is bundled, the
license above governs.

- **OfficeCLI** (`iOfficeAI/OfficeCLI`, Apache-2.0) — `.docx` / `.xlsx` /
  `.pptx` sidecar engine (byte-preserving OOXML editing and
  `officecli watch` render loop). Copyright iOfficeAI.
- **OpenUI** (`thesysdev/open-intelligent-ui`, MIT) — inline generative
  UI (`OpenUI Lang` typed component specs streamed into interactive
  React charts, maps, tables, and widgets). Copyright Thesys.
- **Excalidraw** (MIT) — see Frontend; also the architectural choice
  for the whiteboard engine (chosen over the commercial tldraw SDK).
- **FortuneSheet** (MIT) — spreadsheet engine for the Sheets studio
  (formulas, number formatting, `.xlsx` round-trip paired with
  OfficeCLI). Copyright FortuneSheet contributors.
- **TipTap / ProseMirror / Yjs** (MIT) — see Frontend; the Docs-studio
  collaborative-editing foundation.
- **Tauri** (MIT / Apache-2.0) — see above; desktop shell.
- **whisper.cpp / whisper-rs** (MIT / Unlicense) — local offline
  speech-to-text backend planned for M5 voice dictation
  (`ggml-tiny.en` / `ggml-base.en` weights). Cloud STT via
  OpenAI-compatible `/audio/transcriptions` is implemented in M5/M6.
- **Hermes Agent** (`NousResearch/hermes-agent`, MIT) — SQLite FTS5
  cross-session memory patterns and editable "what the assistant
  remembers" panel.
- **Eigent** (`eigent-ai/eigent`, Apache-2.0) — Project → Conversation →
  Artifacts hierarchy, human-in-the-loop approvals, and scheduled
  recurring workflows.
- **GenOffice** (`genspark-ai/genoffice`, Apache-2.0) — byte-preserving
  Office edit patterns and PDF reader / tracked-changes UX.
- **AionUi** (`iOfficeAI/AionUi`, Apache-2.0) — local-first SQLite state
  design, unified multi-format preview, MCP tool governance.
- **OpenWork** (`different-ai/openwork`, MIT core only) — centralized
  local MCP Server Hub with simple toggleable plugin UX (M6 MCP hub).
  Nothing from OpenWork `/ee` (proprietary) was used.
- **LobsterAI** (`netease-youdao/LobsterAI`, MIT) — strict privilege
  boundary between UI renderer and OS-level execution.
- **CopilotKit / AG-UI** (MIT) — typed event-streaming protocol
  inspiration (`TEXT_DELTA`, `TOOL_CALL_START`, etc. over Tauri
  events).

## Explicitly Excluded

- **Cherry Studio** (`CherryHQ/cherry-studio`, AGPL-3.0) — **no code copied**;
  clean-room UX inspiration only.
- **tldraw** (commercial) — excluded; **Excalidraw** (MIT) is the chosen
  whiteboard engine.
- **OpenWork `/ee`** (proprietary) — never touched.
- **Univer XLSX import/export bridge** (commercial) — excluded; **FortuneSheet
  (MIT) + OfficeCLI (Apache-2.0)** cover `.xlsx` round-trip instead.

## License Compliance

CI must fail on copyleft / commercial-only additions:
`cargo deny check licenses` and an npm `license-checker` equivalent
(see `OPEN_SOURCE_BLUEPRINT.md` §3). New Rust or npm dependencies must
be reviewed against the permissive allow-list (MIT / Apache-2.0 / ISC /
BSD) before merging, and this file updated in the same change.
