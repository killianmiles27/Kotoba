> **Historical reference.** This master spec predates the Kotoba name ("KanaDesk" codename) and describes an early target state. It is retained for context; the current product and design sources of truth are [`PRODUCT.md`](../../PRODUCT.md) and [`DESIGN.md`](../../DESIGN.md) at the repository root, and current shipped behaviour is described in the [README](../../README.md).

# Master Engineering Specification — BYOK AI Cowork Desktop App

> **Working Codename:** `KanaDesk` *(see [THEME_AND_IDENTITY.md](../design/THEME_AND_IDENTITY.md) for 15+ final naming & branding options before creating the GitHub repository)*\
> **Target Audience:** Everyday, non-technical Windows (and macOS/Linux) users who want the exact smoothness, polish, and productivity of the official Claude Desktop & ChatGPT apps — using **their own API keys or subscriptions** with zero lock-in.  
> **Companion Documents:**
> - [OPEN_SOURCE_BLUEPRINT.md](./OPEN_SOURCE_BLUEPRINT.md) — Deep repo analysis, license safety matrix, and exact borrow/adapt plan.
> - [THEME_AND_IDENTITY.md](../design/THEME_AND_IDENTITY.md) — Name ideas, brand/logo concepts, visual themes, and the Reactive Contextual ASCII Background engine spec.
> - [AGENT_UI_TESTING.md](./AGENT_UI_TESTING.md) — Token-efficient UI self-inspection, automated visual-bug linting, and E2E testing harness (no Computer Use required).

---

## 1. Product Vision & Design Principles

Existing BYOK desktop clients (Cherry Studio, LibreChat, OpenWork, etc.) either feel like developer control panels packed with settings jargon, ship bloated 250 MB+ Electron bundles, or lack the cohesive "AI Cowork" studio experience (live collaborative Docs, Slides, Spreadsheets, Design/Infographics, Whiteboard, Generative UI, and a watchable In-App Browser).

This application bridges that gap with five non-negotiable principles:

1. **Consumer-First Simplicity:** Launch → paste an API key (or click Sign in with ChatGPT / auto-detect Ollama & Strata) → pick your models → start working. No YAML, no terminal setup, no "temperature/top_p" walls blocking normal users.
2. **Rust Core, Featherweight Footprint:** Built on **Tauri v2** (Rust backend + native OS WebView2 on Windows). Target installer size **12–22 MB**, cold start **< 1.2s**, idle RAM **< 80 MB**.
3. **Cowork-Grade Polish:** Split-pane workspace with live, color-coded AI presence cursors (`Drafting...`, `Reading page`, `Designing slide...`), simultaneous human + AI editing, inline comments, smooth micro-animations, and native Microsoft Office file formats (`.docx`, `.xlsx`, `.pptx`) alongside PDF/PNG/SVG exports.
4. **Borrow Smart, Respect Licenses:** Stand on the shoulders of permissive (MIT / Apache-2.0) open-source engines (`OpenUI`, `OfficeCLI`, `TipTap`, `FortuneSheet`, `Excalidraw`, `rmcp`, `whisper-rs`) while strictly avoiding copyleft/commercial traps (`Cherry Studio` AGPL-3.0, `tldraw` commercial watermark, `OpenWork /ee`).
5. **Agent-Testable by Design:** Every screen, pane, and studio exposes deterministic accessibility refs and a zero-Computer-Use CDP inspection CLI so the coding agent can test functionality and catch ugly/broken UI cheaply during development.

---

## 2. Technology Stack & Framework Decision

### 2.1 Why Tauri v2 (Rust + Native WebView2) Wins Over Pure-Rust GUI

| Criterion | **Tauri v2 (Rust + React/TS)** *(Chosen)* | Pure Rust (`GPUI` / `Iced` / `Slint`) | Electron |
| :--- | :--- | :--- | :--- |
| **Installer Size (Windows)** | **~15 MB** (uses pre-installed WebView2) | ~10–15 MB | 180–300 MB |
| **Idle RAM** | **~50–80 MB** | ~30–50 MB | 250–500 MB |
| **Rich Text + Live AI Cursor + Comments** | **TipTap / ProseMirror + Yjs** (production-ready) | Must build from scratch (years of work) | Same as Tauri |
| **Spreadsheets + Formulas** | **FortuneSheet (MIT)** / **Univer (Apache-2.0)** | Must build from scratch | Same as Tauri |
| **Whiteboard & Design Canvas** | **Excalidraw (MIT)** + HTML/CSS/SVG artboards | Must build from scratch | Same as Tauri |
| **Interactive Generative UI** | **OpenUI (`open-intelligent-ui`, MIT)** native | Not possible without embedding a browser | Same as Tauri |
| **Embedded Live Browser Pane** | Native **WebView2 child webview** (`WebviewBuilder`) | Must embed CEF anyway (+150 MB) | `<webview>` |
| **Token-Efficient Agent Testing** | **WebView2 CDP + Playwright CLI a11y tree** | Very difficult; forces pixel Computer Use | Same as Tauri |

**Verdict:** **Tauri v2** gives us a true Rust core (speed, memory safety, tiny `.exe`, native OS keychain, native audio capture, native SQLite, native MCP client, native tool sandbox) paired with the world's best document, slide, spreadsheet, chart, and animation rendering engine already installed on Windows 10/11.

### 2.2 Rust Backend Stack (`src-tauri/`)

| Layer | Crate / Tool | License | Role |
| :--- | :--- | :--- | :--- |
| **App Shell** | `tauri` v2 (`unstable` feature for multi-webview) | MIT/Apache-2.0 | Window chrome, IPC commands, events, child webviews |
| **Async Runtime** | `tokio` (full) | MIT | Concurrent streaming, tool execution, scheduler |
| **HTTP / SSE** | `reqwest` + `eventsource-stream` | MIT/Apache-2.0 | Unified LLM streaming client across all providers |
| **Auth / Secrets** | `keyring` v4 + `oauth2` (PKCE) | MIT/Apache-2.0 | Windows Credential Manager / macOS Keychain / Secret Service |
| **Local Database** | `rusqlite` (`bundled`, `fts5`) | MIT | Conversations, projects, artifacts, version history, FTS5 memory |
| **MCP Client** | `rmcp` (Official Rust MCP SDK) | MIT | Connect stdio/SSE MCP tool servers cleanly |
| **Office Sidecar** | `OfficeCLI` (bundled single binary or on-demand download) | Apache-2.0 | Byte-preserving `.docx`, `.xlsx`, `.pptx` generation & `watch` preview |
| **Audio Capture** | `cpal` + `rubato` (resampler) | Apache-2.0/MIT | Low-latency 16kHz mono mic capture + live RMS waveform levels |
| **Local STT** | `whisper-rs` (optional feature/downloadable GGML weights) | Unlicense/MIT | Offline speech-to-text (`ggml-tiny.en` / `ggml-base.en`) |
| **Scheduler** | `tokio-cron-scheduler` | MIT | Recurring "Scheduled" agent tasks |

### 2.3 Frontend Stack (`src/`)

| Layer | Package | License | Role |
| :--- | :--- | :--- | :--- |
| **UI Core** | React 19 + TypeScript 5 + Vite 6 | MIT | Fast HMR, strict typing, widest ecosystem for studios |
| **Styling & Motion** | Tailwind CSS v4 + `framer-motion` + `lucide-react` | MIT/ISC | Design tokens, spring animations, crisp iconography |
| **State** | Zustand + TanStack Query | MIT | Lightweight store for panes, streams, models, artifacts |
| **Docs Studio** | `@tiptap/react` + ProseMirror + `yjs` | MIT | Rich-text co-editing, live AI caret presence, inline comments |
| **Slides Studio** | Custom HTML/CSS/SVG Slide Engine + `pptxgenjs` / OfficeCLI | MIT / Apache-2.0 | 16:9 HTML slides, thumbnail rail, overflow check, `.pptx`/`.pdf` export |
| **Sheets Studio** | `@fortune-sheet/react` (MIT) *(or Univer Core Apache-2.0)* | MIT | Full Excel-like grid, formulas, styling, `.xlsx` round-trip |
| **Design Studio** | HTML/CSS/SVG Artboard + `konva` / `react-konva` (MIT) | MIT | Infographics, posters, social cards, zoom/pan, PNG/SVG/PDF export |
| **Whiteboard** | `@excalidraw/excalidraw` | MIT | Infinite hand-drawn/clean whiteboard & diagram canvas |
| **Generative UI** | `@openuidev/react` (`thesysdev/open-intelligent-ui`) + `recharts` + `mermaid` + `leaflet` | MIT | Inline interactive charts, maps, tables, calculators, diagrams |
| **Markdown & Code** | `react-markdown` + `shiki` + `katex` | MIT | Crisp chat rendering, syntax highlighting, math equations |

---

## 3. First-Run Onboarding, Providers & Model Management

### 3.1 First-Run Experience (Zero Friction)

When launched for the first time (no configured providers in SQLite/Keyring):
1. **Welcome Canvas:** Shows the app logo, optional subtle animated ASCII backdrop, and a clean centered card: *"Connect an AI provider to get started."*
2. **Provider Picker Grid** (visual cards with icons, no URLs required unless Custom):
   - **OpenRouter** — *"One key for 200+ models (Claude, GPT, Gemini, DeepSeek)"*
   - **Anthropic API** — *"Direct Claude models with prompt caching"*
   - **ChatGPT Subscription (OAuth)** — *"Sign in with your existing ChatGPT Plus/Pro/Team account"*
   - **OpenCode Go** — *"Flat-rate subscription gateway for frontier & open models"*
   - **Mistral** — *"Direct Mistral & Codestral models"*
   - **Command Code** — *"CommandCode AI inference catalog"*
   - **Ollama (Local)** — Auto-detects `http://127.0.0.1:11434` (shows green "Detected locally" badge if running!)
   - **Strata (Local)** — Auto-detects local Strata server (and optionally checks `strata-control status` if installed)
   - **Any OpenAI-Compatible API** — Base URL + API Key + optional display name
3. **Instant Validation & Model Picker:**
   - As soon as the user pastes a key (or completes OAuth PKCE in their system browser), Rust validates the key and fetches the provider's live model catalog.
   - The user sees a clean searchable **Model Enable/Disable List** with:
     - Top bulk buttons: **`Enable All`**, **`Disable All`**, **`Recommended Only`** (curated smart defaults so a user on OpenRouter isn't overwhelmed by 350 models!).
     - Per-model toggle switch, friendly display name, context window badge, and capability icons (`Vision`, `Tools`, `Reasoning`, `Audio`).
   - Clicking **`Start Chatting`** saves the secret into the OS Credential Manager (`keyring`) and opens the main workspace immediately.
4. **Multi-Provider Support:** Users can add multiple providers in Settings and switch models seamlessly from the composer dropdown.

### 3.2 Provider Adapter Matrix (Rust `crates/providers/` or `src-tauri/src/providers/`)

All providers implement a single unified Rust trait:

```rust
#[async_trait]
pub trait LlmProvider: Send + Sync {
    fn id(&self) -> &str;
    async fn validate_and_list_models(&self) -> Result<Vec<ModelInfo>, ProviderError>;
    async fn stream_chat(
        &self,
        req: UnifiedChatRequest,
        tx: mpsc::Sender<StreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), ProviderError>;
}
```

| Provider | Auth Method | Endpoint / Protocol | Model Discovery | Special Handling |
| :--- | :--- | :--- | :--- | :--- |
| **OpenRouter** | Bearer API Key | `https://openrouter.ai/api/v1/chat/completions` (OpenAI SSE) | `GET /api/v1/models` | Sends `HTTP-Referer` & `X-Title`; parses reasoning tokens & pricing |
| **OpenCode Go** | Bearer `OPENCODE_API_KEY` | OpenCode Go gateway base URL (OpenAI-compatible SSE) | `GET /v1/models` | Supports `opencode_go/*` model IDs & effort parameters |
| **ChatGPT Sub (OAuth)** | OAuth 2.0 + PKCE (`auth.openai.com`) | `https://chatgpt.com/backend-api/codex/responses` (Responses SSE) | Curated Codex/GPT catalog + account check | Local loopback callback (`http://127.0.0.1:<port>/callback`), auto token refresh via `keyring` |
| **Anthropic API** | `x-api-key` + `anthropic-version` | `https://api.anthropic.com/v1/messages` (Anthropic SSE) | `GET /v1/models` | Native `thinking` budget / effort mapping, `cache_control` breakpoints |
| **Mistral** | Bearer API Key | `https://api.mistral.ai/v1/chat/completions` | `GET /v1/models` | Strict tool-call ID normalization (9-char alphanumeric) |
| **Command Code** | Bearer `COMMAND_CODE_API_KEY` | CommandCode OpenAI-compatible base URL | `GET /v1/models` | Tool-call repair resilience & session caching headers |
| **Ollama** | None (optional Bearer) | `http://127.0.0.1:11434/v1/chat/completions` | `GET /api/tags` | Auto-probes localhost on startup; surfaces pull/running status |
| **Strata** | Optional Bearer | Local Strata OpenAI-compatible URL (configurable, auto-probed) | `GET /v1/models` | Optional health probe via local `strata-control status` if present |
| **Custom OpenAI** | Bearer (optional) | User-supplied `base_url` + custom headers | `GET /models` (fallback: manual model ID entry) | Works with vLLM, LM Studio, Groq, Together, DeepSeek, Fireworks, etc. |

---

## 4. UI Architecture & Claude Cowork-Inspired Polish

### 4.1 Window Chrome & Shell Layout
- **Frameless Native Window** (`decorations: false` in Tauri with native Windows snap/shadow via `window-vibrancy` / custom titlebar drag region).
- **Top Bar (36px height):**
  - Left: Sidebar collapse toggle, Back/Forward navigation arrows, current Conversation title dropdown (rename/pin/delete), Project folder badge.
  - Right: Workspace Mode pills (`Chat` | `Cowork` / active pane toggles for Browser & Artifacts), Share/Export shortcut, native Minimize / Maximize / Close buttons.
- **Left Sidebar (240px collapsible, smoothly animated):**
  - `+ New` primary button
  - Quick nav: `Search` (`Ctrl+K`), `Projects`, `Artifacts`, `Scheduled`, `Plugins` (MCP)
  - `Pinned` section (with customizable subtle color icons)
  - `Recents` chronological list with hover actions
  - Bottom footer: Provider status dot, quick Settings gear, Theme/ASCII toggle.

### 4.2 Home Screen (Empty State)
- Centered editorial greeting (*"Good evening, [Name]"*) paired with the brand mark.
- **Elevated Composer Card:**
  - Auto-expanding multi-line input (`How can I help you today?`)
  - Bottom-left: `+` attach button (files, images, folders, `.docx`/`.xlsx`/`.pptx`/`.pdf`), `Project or folder v` picker.
  - Bottom-right:
    - **Microphone button** (click to dictate with live animated waveform, chevron for mic/STT engine picker, waveform icon for continuous Voice Mode).
    - **Model & Effort pill** (e.g., `Claude Sonnet · Medium`, `GPT-5 · Auto`, `Qwen Local`) — opens a fast searchable popover grouped by provider.
- **Recent Artifacts Strip** directly below the composer: 3–4 visual thumbnail cards of recent Docs, Slides, Sheets, Designs, and Whiteboards so users can jump back into work with one click.

### 4.3 Split-Pane Workspace & Live AI Presence
When the AI opens a Browser, Doc, Slide deck, Sheet, Design, or Whiteboard:
- The main view smoothly transitions (`cubic-bezier(0.22, 1, 0.36, 1)`, 280ms) into a **Resizable Split Pane**:
  - **Left Pane (default 36%, min 300px):** Chat thread with collapsible tool-activity groups (`Used the browser (16 actions) >`, `Updated Doc content 1m 47s >`), inline artifact cards, and the reply composer.
  - **Right Pane (default 64%):** The active Studio or Live Browser.
- **Right Pane Header:**
  - Title dropdown menu matching Claude Docs UX: `Updated X ago`, `Show all comments`, `Version history`, `Export (.docx / .pptx / .xlsx / .pdf / .png)`, `Pop out` (opens in a separate Tauri window), `Pin`, `Rename`, `Duplicate`, `Move to project...`, `Delete`.
  - Right controls: Mode pill (e.g., `Editing v`), `Expand fullscreen`, `Close pane`.
- **Live AI Presence Cursor System (Signature Polish Detail):**
  - Every studio renders a smooth, spring-interpolated **AI Presence Cursor** whenever the agent is actively working:
    - **Docs:** Vertical glowing caret + terracotta pill (`Assistant`) moving live as text streams in, with newly written characters fading from muted gray to crisp foreground ink.
    - **Slides:** Amber pointer cursor + pill (`Assistant is working...` / `Assistant`) hovering over the thumbnail rail and active slide during layout generation.
    - **Design:** Violet pointer cursor + pill moving across artboard elements.
    - **Live Browser:** Coral pointer cursor + action pill (`Reading page`, `Clicking link`, `Scrolling...`) smoothly gliding to target bounding boxes before clicking/reading.
- **Bottom Floating Studio Pill Toolbar:**
  - Centered floating glassmorphic pill at the bottom of the right pane with studio-specific quick tools (Typography, Table, Image, List, Comment) and a prominent **`Ask Assistant`** button that opens an inline prompt anchored to the user's current text selection or canvas element.

---

## 5. Deep Feature Specifications

### 5.1 Studio 1: Collaborative Docs (`.docx`, `.md`, `.pdf`)
- **Engine:** **TipTap v2 (ProseMirror)** backed by an in-memory **Yjs** document synced to SQLite snapshots.
- **Why Yjs locally?** It allows the **user to type, edit, and highlight-comment simultaneously** while the AI agent streams edits into another section of the same document without cursor jumps or race conditions!
- **Outline-First Streaming Pattern:** Just like Claude Docs, when drafting a long paper/report, the AI can first insert structured muted-gray outline placeholders (`[Abstract: ~150 words]`, `[Introduction]`, `[References]`), then replace each section live with streaming prose while the AI caret tracks progress.
- **Inline Comments:** Users highlight any text → click Comment icon in floating bar → leave a note (`"Make this more concise"` or `"Add 2025 citation"`). Clicking **`Ask Assistant`** on a comment thread sends the exact highlighted anchor + comment to the LLM, which applies a targeted patch or suggestion.
- **Modes:** `Editing` (direct edits), `Suggesting` (tracked insertions/deletions with Accept/Reject), `Viewing` (clean reader).
- **Microsoft Word Export/Import (`.docx`):**
  - Powered by **OfficeCLI (Apache-2.0)** sidecar (with Rust/JS fallback for simple docs).
  - Supports proper Word styles, APA/MLA margins, Times New Roman / custom fonts, page breaks, hanging indents, tables, embedded images, and Word comments.
  - **Self-Check Loop:** After exporting `.docx`, the agent can invoke `officecli` preview rendering to inspect formatting before presenting the final downloadable file card in chat.

### 5.2 Studio 2: Slideshow Builder (`.pptx`, `.pdf`)
- **Architecture (HTML/CSS/SVG First → Native `.pptx` Export):**
  - Each deck is stored as a lightweight local folder: `deck.json` (metadata, theme tokens, slide order), `deck.css` (shared typography & palette), and `slide-01.html` ... `slide-N.html` (fixed 16:9 `1280×720` canvas scaled smoothly to viewport).
  - **Visual Polish:** Because slides are rendered as real HTML/CSS/SVG inside the studio, typography, grids, charts, icons, and custom SVG illustrations look magazine-grade — never like ugly auto-generated bullet dumps.
  - **Self-Verification Against Overflow:** Before finalizing, the studio/agent renders thumbnails into a contact sheet (or runs DOM overflow measurements: `scrollHeight > 720 || scrollWidth > 1280`) to automatically detect and fix clipped text!
  - **UI:** Left scrollable thumbnail rail (`+` add slide, drag-to-reorder, shimmer skeletons during generation), main zoomed 16:9 stage, bottom floating toolbar (`Text`, `Image`, `Chart`, `Shapes`, `Comment`, `Ask Assistant`), top-right `Present` (fullscreen slideshow with keyboard navigation) & `Export`.
  - **`.pptx` Export:** Converts structured slide elements + rendered SVG visuals into an editable PowerPoint `.pptx` via **OfficeCLI** / `pptxgenjs` (preserving editable text boxes, shapes, tables, and high-DPI charts).

### 5.3 Studio 3: Spreadsheets (`.xlsx`, `.csv`)
- **Engine:** **FortuneSheet (MIT)** *(pure MIT, zero paywall; Univer Core Apache-2.0 is an optional upgrade path)*.
- **Capabilities:** Multi-sheet tabs, real Excel formula evaluation (`SUM`, `AVERAGE`, `VLOOKUP`, `IF`, `INDEX/MATCH`, etc.), number formatting (currency, %, dates), conditional formatting, cell comments, and inline chart cards.
- **AI Co-Editing:** Agent tools (`sheet_set_cells`, `sheet_apply_formula`, `sheet_format_range`, `sheet_create_chart`) animate a highlighted range cursor as cells populate.
- **`.xlsx` Round-Trip:** Import existing user `.xlsx`/`.csv` files cleanly and export native `.xlsx` via **OfficeCLI** / `exceljs` preserving formulas and styles.

### 5.4 Studio 4: Design & Infographics (`.png`, `.svg`, `.pdf`)
- **Engine:** Zoomable/pannable artboard canvas (`Page 1 v`, grid overview, zoom slider) hosting structured HTML/CSS/SVG artboards + interactive layer editing (click any text block to edit inline, drag/resize frames, swap color palettes).
- **Use Cases:** Infographics (tall vertical `800×2400` layouts like the sleep study screenshot), flyers, social media graphics, resumés, one-pagers.
- **Design System Memory:** Users can save brand palettes/fonts (e.g., *"My Brand"* or *"Cairn"*) and the AI asks whether to reuse a saved design system or craft a fresh look for the topic.
- **Export:** High-DPI (2x/3x) PNG, vector SVG, or print-ready PDF.

### 5.5 Studio 5: Whiteboard & Diagrams (`.excalidraw`, `.svg`, `.png`)
- **Engine:** Embedded **`@excalidraw/excalidraw` (MIT)** themed to seamlessly match the app's dark/light palette.
- **AI Drawing Tools:** Agent can generate and update flowcharts, system architectures, mind maps, wireframes, and sticky-note clusters via structured Excalidraw JSON / Mermaid-to-Excalidraw conversion, while the user draws and rearranges freely alongside it.

### 5.6 Inline Generative UI (`OpenUI` — `open-intelligent-ui`, MIT)
- Inside normal chat responses (without even needing to open the right pane), the model can emit **OpenUI declarative component specs** that stream directly into native, theme-matched interactive React components:
  - Interactive Charts (`Recharts`: bar, line, area, pie, scatter with tooltips & filters)
  - Interactive Maps (`Leaflet` with pins, routes, choropleths)
  - Sortable / Searchable Inline Tables (with one-click *"Open in Sheets"* button)
  - Interactive Calculators, Sliders, Flashcards, Quizzes, and Timelines (local client state — tweaking sliders never costs extra LLM tokens!)
  - Mermaid Diagrams (zoomable, copyable)
- **Graceful Fallback:** For smaller/local models that struggle with OpenUI Lang, a lightweight JSON-tool fallback (`render_widget`) ensures charts, tables, and diagrams still work reliably across every provider.

### 5.7 Watchable In-App Live Browser
- **Goal:** The AI browses websites inside the app's right pane — **never hijacking the user's personal Chrome/Edge** — while the user watches in real time and can click/scroll/log in manually at any moment.
- **Implementation (Tauri v2):**
  - Uses a **Tauri v2 child WebView** (`WebviewBuilder::new("agent-browser", ...)` attached to the main window and dynamically positioned to match the right-pane viewport bounds via ResizeObserver IPC).
  - Runs with an **isolated WebView2 user-data profile** (`AppData/browser-profile/`) so cookies/sessions persist safely inside the app without touching the user's system browser.
  - **Chrome Chrome UI (rendered in React above the child webview):** Tab bar (`Tab Title x +`), Back, Forward, Reload, editable URL bar, *"Open in external browser"*, *"Take control / Pause AI"*.
  - **Agent Control Protocol (Fast & Token-Efficient):**
    - Controlled via an injected initialization bridge + WebView2 CDP (`localhost` debug pipe when enabled) exposing **Accessibility Tree snapshots with short refs** (`[e1] link "Sleep Facts"`, `[e2] input "Search"`), `browser_navigate`, `browser_click(ref)`, `browser_type(ref, text)`, `browser_scroll`, `browser_extract_markdown`, and `browser_screenshot` (only when visual layout matters).
    - **Animated AI Cursor Overlay:** Before executing any click/scroll/read, the injected overlay smoothly glides a terracotta cursor + status pill (`Reading page`, `Clicking "Sleep Facts"`, `Typing...`) to the element's bounding rect!

### 5.8 Voice & Microphone Input
- **Composer Controls:**
  - **Dictation Mode (Mic Icon):** Click (or hold hotkey) to speak → live smooth frequency/waveform bars animate inside the composer → transcribes directly into the prompt box.
  - **Conversational Voice Mode (Waveform Icon):** Hands-free push/VAD turn-taking with optional TTS readback (OS native TTS or OpenAI/ElevenLabs TTS if configured).
- **Rust Audio Pipeline:**
  - `cpal` captures raw PCM → downsamples to 16kHz mono via `rubato` → computes real-time RMS amplitude levels streamed to the frontend at 30fps for the waveform UI.
  - **Transcription Backends (User-Selectable):**
    1. **Local Offline (Default for privacy):** `whisper-rs` with one-click in-app download of `ggml-tiny.en.bin` (~75 MB) or `ggml-base.en.bin` (~142 MB).
    2. **Cloud STT:** Uses user's existing OpenAI / Groq / OpenRouter audio transcription API if selected.

### 5.9 Agent Loop, Local Projects, Memory, Plugins (MCP) & Scheduling
- **Workspace Hierarchy** *(adapted from Eigent)*: `Project (optional local folder)` → `Conversation` → `Artifacts`.
- **Agent Tool Loop (Rust):**
  - Streams assistant tokens + tool calls (`browser_*`, `doc_*`, `slide_*`, `sheet_*`, `design_*`, `whiteboard_*`, `file_*`, `widget_*`, `memory_*`, plus connected MCP tools).
  - **Human-in-the-Loop Safety:** Read-only tools (web search, reading attached files, creating artifacts) run automatically; writing to arbitrary user folders or running shell commands requires a clean inline *"Allow / Allow for this project / Deny"* card.
- **Persistent Memory** *(adapted from Hermes Agent)*:
  - SQLite FTS5 full-text search across past conversations + an editable *"What the assistant remembers about you"* memory panel (100% transparent, user can edit/delete any fact).
- **Plugins (MCP Hub)** *(adapted from OpenWork / AionUi)*:
  - Built-in `rmcp` client. Non-technical users toggle curated MCP integrations (Web Search, Notion, Google Drive, Calendar, Filesystem) with simple form fields — power users can paste any standard `mcp.json` block.
- **Scheduled Tasks:**
  - Simple natural-language schedule UI (*"Every weekday at 8:00 AM, research top AI news and create a 1-page briefing Doc"*), executed by `tokio-cron-scheduler` while the app is running (with optional Windows tray minimize).

---

## 6. Repository & Directory Structure

```text
<repo-name>/
├── src-tauri/                  # Rust backend (Tauri v2)
│   ├── Cargo.toml
│   ├── tauri.conf.json
│   └── src/
│       ├── main.rs             # Entry point, single-instance, tray, dev QA flags
│       ├── commands/           # Tauri IPC handlers (chat, providers, artifacts, audio, browser)
│       ├── providers/          # Unified LlmProvider trait + 9 provider adapters + OAuth PKCE
│       ├── agent/              # Tool-calling loop, approval gates, context compaction
│       ├── browser/            # Child WebviewBuilder lifecycle, bounds sync, CDP/bridge
│       ├── office/             # OfficeCLI sidecar runner & .docx/.xlsx/.pptx pipelines
│       ├── audio/              # cpal capture, rubato resampler, whisper-rs / cloud STT
│       ├── mcp/                # rmcp client manager & plugin registry
│       ├── storage/            # SQLite schema, migrations, FTS5 memory & artifact versions
│       ├── scheduler/          # tokio-cron-scheduler background jobs
│       └── qa/                 # Dev-only --qa-port RPC for token-efficient agent testing
├── src/                        # React 19 + TypeScript frontend
│   ├── app/                    # Shell, Custom Titlebar, Sidebar, SplitPane, Command Palette
│   ├── theme/                  # Design tokens, Themes, Reactive ASCII Canvas Engine
│   ├── features/
│   │   ├── onboarding/         # First-run wizard & Model Enable/Disable manager
│   │   ├── chat/               # Message list, Composer, Voice waveform, Tool step accordions
│   │   ├── openui/             # OpenUI generative component registry (charts, maps, tables)
│   │   ├── browser-pane/       # Browser tab/URL chrome + AI cursor overlay bridge
│   │   └── studios/
│   │       ├── docs/           # TipTap + Yjs + AI Caret + Comments + Export menu
│   │       ├── slides/         # HTML/CSS/SVG Slide Studio + Thumbnail rail + Present mode
│   │       ├── sheets/         # FortuneSheet + Formula bar + AI range cursor
│   │       ├── design/         # Infographic/Poster Artboard Studio
│   │       └── whiteboard/     # Excalidraw MIT wrapper + AI diagram tools
│   └── lib/                    # Tauri IPC typed wrappers, Zustand stores
├── scripts/
│   └── ui-qa.mjs               # Token-efficient Playwright CDP a11y + layout-bug linter CLI
├── docs/                       # Spec, Open-Source Blueprint, Theme Guide, QA Guide
└── THIRD_PARTY_NOTICES.md      # Full MIT / Apache-2.0 attributions
```

---

## 7. Phased Implementation Plan (Milestones for the Coding Agent)

Build strictly in vertical, testable milestones. After **every milestone**, run the automated checks in [AGENT_UI_TESTING.md](./AGENT_UI_TESTING.md) (`cargo check`, `npm run typecheck`, `ui-qa snapshot`, `ui-qa audit`) before moving on.

| Milestone | Scope | Exit Criteria |
| :--- | :--- | :--- |
| **M0: Walking Skeleton & QA Harness** | Tauri v2 + React 19 + Tailwind v4 shell, custom frameless titlebar, collapsible sidebar, SQLite migrations, `keyring` integration, and working `scripts/ui-qa.mjs` CDP harness. | App launches < 1.5s; `ui-qa audit` passes with 0 errors and 0 layout overflows across 3 viewport sizes. |
| **M1: Providers, Onboarding & Core Chat** | First-run wizard, all 9 provider adapters (incl. ChatGPT OAuth PKCE, OpenRouter, OpenCode Go, Ollama, Strata, Anthropic, Mistral, Command Code, Custom), live Model Enable/Disable manager, streaming Markdown/Code/KaTeX chat, Projects & FTS5 search. | User can add a provider, toggle models, stream responses with thinking/tool accordions, and switch models mid-app. |
| **M2: Split-Pane Docs Studio + OfficeCLI** | Resizable split-pane shell, TipTap + Yjs live collaborative Docs, terracotta AI streaming caret, outline-first drafting, inline highlight comments, title dropdown menu, version history, and `.docx` export via OfficeCLI. | Agent streams an APA-style Doc while user types simultaneously; comments work; exported `.docx` opens cleanly in Word. |
| **M3: Slides, Sheets, Design & Whiteboard** | HTML/CSS/SVG Slides Studio (with overflow self-check & `.pptx` export), FortuneSheet Spreadsheets (`.xlsx` round-trip), Design/Infographic Artboard (`.png`/`.svg`/`.pdf`), and Excalidraw Whiteboard. | All 4 studios render with live AI presence cursors, floating bottom toolbars, and working native exports. |
| **M4: Inline OpenUI + Watchable Browser** | `open-intelligent-ui` (MIT) inline interactive charts/maps/tables/widgets in chat; Tauri v2 child-webview Live Browser with tab bar, isolated profile, a11y-ref agent tools, and animated AI cursor pill (`Reading page`). | Agent researches a live website visibly in the right pane and renders an interactive chart inline in chat. |
| **M5: Voice Input, ASCII Backdrop & Polish** | `cpal` + `whisper-rs` / Cloud STT microphone dictation with live waveform; Reactive Contextual ASCII/Kana Canvas background (opt-in, AI-generated per topic); theme selector; keyboard shortcuts; pop-out windows. | Smooth 60fps cursor-reactive ASCII backdrop (<1% CPU), working mic dictation, polished animations. |
| **M6: MCP Plugins, Memory, Scheduler & Packaging** | `rmcp` Plugin Hub UI, editable cross-session memory, `tokio-cron-scheduler` Scheduled tasks, Windows `.exe` (NSIS) & `.msi` single-file release build + `THIRD_PARTY_NOTICES.md`. | Clean Windows installer < 25 MB; full E2E QA suite green; zero console/layout defects. |
