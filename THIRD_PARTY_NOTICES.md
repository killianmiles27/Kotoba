# Third-Party Notices — Kotoba

Kotoba is licensed under **AGPL-3.0-only** (see [`LICENSE`](LICENSE)). It is built on open-source libraries listed below. Full license texts are distributed with each respective package (`node_modules/<pkg>/LICENSE*`, the Cargo registry cache, and the lockfiles `package-lock.json` / `src-tauri/Cargo.lock`); this file is the attribution ledger and must be updated in the same change whenever a direct dependency is added or removed.

Direct dependencies are permissively licensed (MIT / Apache-2.0 / ISC / BSD, and SIL Open Font License for the bundled fonts). Transitive dependencies carry their own licenses as recorded in their package metadata.

## Applications & platforms

- **Tauri** (MIT / Apache-2.0) — `tauri`, `tauri-build`, `@tauri-apps/api`, `@tauri-apps/cli`. Desktop shell + IPC. Copyright The Tauri Authors.
- **WebView2** (Microsoft) — Chromium runtime pre-installed on Windows, used as the app's webview.

## Rust backend (`src-tauri/`, direct dependencies from `Cargo.toml`)

- **Tauri** (MIT / Apache-2.0) — desktop shell, window chrome, IPC commands, and the native child WebView used by the Live Browser pane.
- **Serde / serde_json / yaml_serde** (MIT / Apache-2.0) — serialization for IPC, storage rows, and policy/skill manifests. (The v1.0.1 release used `serde_yaml`; the current tree uses the maintained `yaml_serde` fork.)
- **Tokio** (MIT) — async runtime (streaming, background ticker).
- **Rusqlite** (MIT) — SQLite bindings (`bundled`), including FTS5 used for memory/knowledge search.
- **Keyring** (MIT / Apache-2.0) — OS credential-manager access (Windows Credential Manager / macOS Keychain / Secret Service).
- **Reqwest** (MIT / Apache-2.0) — HTTP/SSE client for provider adapters, web fetching, and speech-to-text requests (rustls TLS).
- **Axum** (MIT) — loopback QA RPC HTTP server (dev/QA mode only).
- **dom_smoothie / htmd** — HTML-to-markdown conversion for web-page extraction.
- **Zip / flate2** — ZIP archive support (artifact export / packaging helpers).
- **UUID** (MIT / Apache-2.0) — identifier generation.
- **Chrono** (MIT / Apache-2.0) — date/time.
- **Thiserror** (MIT / Apache-2.0) — error types.
- **Tracing / tracing-subscriber** (MIT) — logging.
- **Futures-util** (MIT / Apache-2.0) — stream combinators for SSE.
- **Async-trait** (MIT / Apache-2.0) — provider trait objects.
- **Tokio-util** (MIT / Apache-2.0) — `CancellationToken` for stream cancellation.
- **Base64** (MIT / Apache-2.0) — decoding recorded audio for STT.
- **SHA-2** (MIT / Apache-2.0) — hashing helpers.
- **Rand** (MIT / Apache-2.0) — random helpers.
- **URL** (MIT / Apache-2.0) — URL parsing.
- **ed25519-dalek** (MIT / Apache-2.0) — Ed25519 signatures for audit checkpoints and signed skill/policy bundles.
- **aes-gcm** (MIT / Apache-2.0) — AES-256-GCM authenticated encryption module.
- **regex** (MIT / Apache-2.0) — pattern scanning.
- **clap** (MIT / Apache-2.0) — argument parsing for `kotoba-cli`.
- **hex** (MIT / Apache-2.0) — hex encoding/decoding of digests and signatures.
- **webview2-com / windows-core / windows-sys** (MIT / Apache-2.0) — Windows WebView2 embedding and Job Object / process APIs (Windows target only). Copyright Microsoft Corporation.

## Frontend (`src/`, direct dependencies from `package.json`)

- **React** (MIT) — `react`, `react-dom`, `@types/react`, `@types/react-dom`.
- **Vite** (MIT) — `vite`, `@vitejs/plugin-react`.
- **TypeScript** (Apache-2.0) — `typescript`.
- **Tailwind CSS** (MIT) — `tailwindcss`, `@tailwindcss/vite`.
- **Fontsource variable fonts** (SIL Open Font License 1.1) — `@fontsource-variable/jetbrains-mono`, `@fontsource-variable/plus-jakarta-sans`, `@fontsource-variable/source-serif-4`. Bundled locally; the app does not fetch fonts from a CDN.
- **Zustand** (MIT) — `zustand`. Application store.
- **Framer Motion** (MIT) — `framer-motion`. Micro-animations and layout transitions.
- **Lucide** (ISC) — `lucide-react`. Icon library.
- **TipTap** (MIT) — `@tiptap/core`, `@tiptap/pm`, `@tiptap/starter-kit`, `@tiptap/extension-highlight`, `@tiptap/extension-placeholder`, `@tiptap/extension-underline`. Docs-studio rich-text editing (ProseMirror-based).
- **Excalidraw** (MIT) — `@excalidraw/excalidraw`. Whiteboard & diagram engine. Copyright Excalidraw.
- **Recharts** (MIT) — `recharts`. Interactive charts for generative UI.
- **Mermaid** (MIT) — `mermaid`. Text-to-diagram rendering.
- **KaTeX** (MIT) — `katex`, `rehype-katex`, `remark-math`. Math rendering in chat and documents.
- **React Markdown** (MIT) — `react-markdown`, `remark-gfm`. Markdown rendering in chat and documents.
- **Playwright Core** (Apache-2.0) — `playwright-core`, QA harness only (`scripts/`); not shipped in the app bundle.

## Architectural inspiration

Early research into reference projects (and which licenses permit borrowing or adapting their patterns) is retained in [`docs/reference/OPEN_SOURCE_BLUEPRINT.md`](docs/reference/OPEN_SOURCE_BLUEPRINT.md). Notable positions from that audit, still in effect:

- **Cherry Studio** (AGPL-3.0) — no code copied; clean-room UX inspiration only.
- **tldraw** (commercial) — not used; Excalidraw (MIT) is the whiteboard engine.
- **OpenWork `/ee`** (proprietary) — never used; only the MIT-licensed core concept informed the MCP hub design.
- **OfficeCLI follow-up paths** — Kotoba uses its native Rust Office engine; see the blueprint for the original analysis.

## Adding dependencies

Before adding a Rust or npm dependency:

1. Check its license against this ledger — permissive licenses (MIT / Apache-2.0 / ISC / BSD / OFL for fonts) only; copyleft (GPL/AGPL) or commercial-only packages are a release blocker unless the maintainers explicitly approve an exception here.
2. Update this file in the same change.
3. Bring any license/attestation CI gate into agreement with the new entry.
