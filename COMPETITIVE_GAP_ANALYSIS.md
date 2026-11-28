# Apsis — Competitive & Gap Analysis

> **Scope:** Deep, feature-by-feature audit of Apsis (`C:\DEV\Kotoba-`, Tauri v2 + Rust + React 19) against Claude Cowork / Claude Desktop / Artifacts / Computer Use / Claude in Chrome, ChatGPT Work / Canvas / Operator (CUA) / Deep Research / Projects / Connectors / Codex, and the top open-source cowork / desktop-agent / browser-agent apps on GitHub.
> **Date:** 26 Nov 2026 (research snapshot). Competitor facts were gathered in this pass via live web search of official help centers/docs (Anthropic, OpenAI, vendor GitHubs) plus a line-by-line audit of Apsis source. Dates below reflect found vendor timelines (e.g. Claude Cowork research preview 12 Jan 2026, GA 9 Apr 2026; ChatGPT agent 17 Jul 2025 folding in Operator; "ChatGPT Work" branding 9 Jul 2026; ChatGPT Canvas retired in favor of writing blocks).
> **Method note:** Apsis claims are cited to exact files/lines so any engineer can verify. Competitor claims cite vendor docs/help centers found via search. Where a vendor does not publish a spec (e.g. whether Deep Research subthreads run in parallel), this report says so instead of guessing.
> **Companion docs:** `SPEC.md` (the original vision/milestones M0–M6), `OPEN_SOURCE_BLUEPRINT.md` (license-safe borrow plan), `PRODUCT.md`, `DESIGN.md`, `BRANDING_AND_DESIGN_SYSTEM.md`. This report is the *reality check* against those specs.

---

## Table of Contents

1. [Executive Summary](#1-executive-summary)
2. [Apsis Reality Check — What Exists / What Is Stubbed / What Is Missing](#2-apsis-reality-check--what-exists--what-is-stubbed--what-is-missing)
3. [Competitor Snapshots](#3-competitor-snapshots)
   - 3.1 Claude family
   - 3.2 ChatGPT family
   - 3.3 Open-source cowork / desktop / browser agents
4. [Full Feature-by-Feature Matrix (12 Categories)](#4-full-feature-by-feature-matrix)
5. [Prioritized Roadmap (P0 → P1 → P2) with Tauri v2 + Rust + React 19 Architecture](#5-prioritized-roadmap)
6. [Risks, Moats & What NOT to Build](#6-risks-moats--what-not-to-build)
7. [Appendix A — Apsis File Inventory (audited)](#7-appendix-a--apsis-file-inventory-audited)
8. [Appendix B — License Traps to Keep Avoiding](#8-appendix-b--license-traps-to-keep-avoiding)
9. [Appendix C — Verification & Methodology](#9-appendix-c--verification--methodology)

---

## 1. Executive Summary

### 1.1 The one-paragraph verdict

Apsis is a genuinely impressive **local-first shell with five studio surfaces and a real agent loop** — and it is also a **demo-grade cowork app that cannot yet do the single thing every competitor lists first: ingest the user's files and let the agent edit them**. The native Tauri/Rust lightness, BYOK multi-provider chat, the watchable WebView2 browser, the TipTap/Yjs + Excalidraw + OOXML-export stack, and the Orbital Void identity are real, shipped strengths. But the "Attach file" button is **literally disabled** in the composer (`src/app/HomeView.tsx`, `title="File attachments are not available yet"`), MCP/scheduler/memory are **database tables and IPC commands with no user interface and no wiring into the agent**, the agent can **create artifacts but can never edit them**, voice dictation calls transcription with an **empty audio string**, and there is **no code sandbox, no subagents, no approval gate, no RAG, no branching, and no offline/local-STT path** despite `SPEC.md` promising all of them. Against Claude Cowork (folder-mounted local editing + artifacts + computer use) and ChatGPT Work (files + Canvas/writing blocks + Operator browser + Deep Research + connectors + scheduled tasks), Apsis today loses on **every table-stakes workflow that involves the user's own data**. The gap is closeable — the architecture is sound — but it must be closed in the P0 order below, not by adding more studios.

### 1.2 Where Apsis already beats or matches competitors

| # | Apsis strength | Why it matters (vs. field) |
|---|---|---|
| **W1. Featherweight native shell** | Tauri v2 + WebView2, Rust backend, code-split studios via `React.lazy` (`src/App.tsx`), `dist/` ≈ 16 MB with Excalidraw (6.4 MB) and Mermaid (5.1 MB) as lazy chunks. Target per `SPEC.md`: 12–22 MB installer, <1.2 s cold start, <80 MB idle. | Most OSS cowork apps are Electron (Cherry Studio ~250 MB+, IDE-class) or Docker self-host (Open WebUI, LibreChat, AnythingLLM server, Skyvern). Jan's Windows installer alone is ~545 MB; Goose ~156 MB; Msty ~228 MB (2025–26 releases found via search). Apsis is the onlyбеж entry here that can credibly claim **native-desktop lightness** — see §6 for what it takes to keep that claim true as features land. |
| **W2. Five-studio breadth** | Docs (TipTap/Yjs), Slides (1280×720 HTML/CSS/SVG + overflow check + Present mode), Sheets (custom grid + formula engine), Design (zoomable artboard), Whiteboard (Excalidraw) + watchable Live Browser child webview + inline Recharts/Mermaid widgets. | Claude has Docs/Slides/Design artifacts; ChatGPT Work produces editable doc/sheet/deck *files* and Sites; OSS apps mostly stop at chat + docs (Cherry, LibreChat, Open WebUI) or are browser/coding agents (Goose, OpenHands, Browser-Use). **No OSS competitor ships this five-surface suite.** Breadth is Apsis's best differentiator — but see §2: breadth ≠ depth (agent edits, imports, charts are missing). |
| **W3. BYOK + OAuth, no lock-in** | 10 provider kinds (`src-tauri/src/providers/mod.rs`): OpenRouter, Authropic, ChatGPT OAuth (real PKCE loopback + token exchange in `chatgpt_oauth.rs`), OpenCode Go, Mistral, Command Code, Ollama, Strata, Custom OpenAI, Mock Studio. OS-keyring secret store with chunking (`secrets/mod.rs`), Ollama/Strata auto-probe, curated `is_recommended` model list. | Claude/ChatGPT are subscription-only. Cherry/LibreChat/Open WebUI/Jan/Msty are also BYOK but with AGPL/Docker/heavier setups (see Appendix B). Apsis's out-of-box "paste key → pick models → chat" in `OnboardingModal.tsx` is genuinely consumer-grade. **Keep this sacred; every P0/P1 feature must preserve BYOK.** |
| **W4. Watchable, safe-by-default browser** | Tauri child `WebviewBuilder` ("agent-browser"), DOM+a11y numbered refs, animated violet cursor overlay + labels, SSRF guard (`public_addresses()` + redirect re-pin in `browser/mod.rs`), `public_addresses`-checked `fetch_public_page`, strict `sanitize_html`/`safe_style` allowlists in `agent_tools.rs`. | ChatGPT Operator / Claude in Chrome are cloud-/extension-based and operate *inside the user's real browser* or cloud. Apsis's **isolated in-app browser that never hijacks the user's Chrome** plus SSRF + sanitization is a privacy moat OSS (Browser-Use, Skyvern, OpenHands browser) and hyperscalers do not emphasize. This is the correct foundation for computer-use — it just needs vision/approvals/downloads (see Category 2). |
| **W5. Agent loop + office export that works** | 20-round Rust tool loop (`commands/mod.rs::send_chat_message`), 11 tools (`agent_tools.rs`), typed `chat://stream` / `doc://stream` / `agent://ui` events, native OOXML `.docx`/`.pptx`/`.xlsx`/`.csv` builders in `office/mod.rs` (valid-zip tests), QA harness (`scripts/ui-qa.mjs`, `qa/mod.rs`, CDP refs) + mock studio for zero-cost testing. | Many OSS clones have weaker or no document export; Claude/ChatGPT export is file-download only. Apsis's **QA harness and mock provider** are unusually good for an early-stage app and should be treated as infrastructure, not scaffolding. |
| **W6. Orbital Void identity** | Live 3D ASCII Saturn (`SaturnAsciiCanvas.tsx`), progressive starfield, glint grammar (violet=AI acting / mint=verified / cyan=locus), telemetry strip, 236 px rail, 36 px drag titlebar with true Windows caption proportions. | No competitor has a comparably coherent visual identity. **But identity does not retain users who cannot attach a PDF.** Invest in identity *after* P0 table stakes (see §6). |

### 1.3 The biggest existential gaps (in order)

| Rank | Gap | One-line evidence | Why existential |
|---|---|---|---|
| **G1. No files, no folders, no RAG** | Attach button disabled; zero ingestion code; no embeddings/vector store; Projects are name+color only (`WorkspaceViews.tsx` never sets `path`). | Claude Cowork's headline is **folder mount + local file editing**; ChatGPT Projects/Deep Research/Code Interpreter all start from **uploads**; Cherry/Open WebUI/AnythingLLM/LibreChat/SurfSense all ship **knowledge bases**. Apsis cannot answer "summarize this PDF" — the #1 cowork job. |
| **G2. MCP / Memory / Scheduler are dead-ends** | `mcp/mod.rs`: *"full `rmcp` client … intentionally out of scope"* — only PATH probe. `scheduler/mod.rs`: 60 s ticker that *only logs*; `run_task_now` never auto-fires. Memory tables exist but **no UI page renders memories/scheduled/MCP** (grep of `src/` finds zero renderers) and `send_chat_message` **never injects memories** into history/system prompt. | SPEC M6 promises a Plugin Hub, editable memory, scheduled tasks. Today a user can seed them via QA/IPC but **cannot see, edit, or benefit from them**, and the LLM has never heard of MCP. This is worse than not having them — it misleads. Either wire or explicitly cut. |
| **G3. Create-only agent; Docs "Ask Apsis" is a fixed-outline overwrite** | Tools are `create_doc/slides/design/sheet` + `export_artifact` only. `stream_doc_draft` (`commands/mod.rs`) hardcodes `DOC_OUTLINE` = Abstract/Introduction/Key Findings/Conclusion; mock bodies are 4 canned strings; `DocsStudio.handleAskSubmit` sends only the prompt, discarding selection anchor/comment. No `doc_patch`, no diff, no Suggesting mode. | Claude's value prop is **inline comments + "Edit with Claude" on a selection**, ChatGPT Canvas/writing blocks let you **highlight → revise that passage** with undo/redo. Apsis's studios are *display* surfaces for one-shot generations, not co-editing surfaces. Whiteboard has **no agent tool at all**. |
| **G4. No sandbox, no subagents, no compaction, no approvals, no cost meter** | No Python/JS execution (Cargo has no pyo3/sidecar; no `execute_code` tool). Agent is strictly sequential (`for round in 0..MAX_ROUNDS`, one tool at a time). `chat_history` replays *all* messages. No Allow/Deny card anywhere. No `usage`/`cost` columns, no token counts in `messages` table. | ChatGPT Code Interpreter runs Python for charts/data; Cursor/Codex/Goose/DeerFlow run **parallel subagents** with `/compact`/summarization and usage dashboards. Without approvals + sandbox, Apsis cannot safely add shell/filesystem/computer-use. Without compaction/cost, long cowork sessions degrade and surprise-bill. |
| **G5. Browser is research-only; voice is a placeholder** | Browser actions: open/read/scroll/click/type/highlight only; public-URL-only (no login, no downloads, no screenshots/vision, no coordinate clicks). Voice: `handleToggleDictation` calls `transcribeAudio("", "audio/webm")` with **no mic capture**; Cargo lacks `cpal`/`rubato`/`whisper-rs` promised in SPEC. | Operator/Claude in Chrome/Computer Use take **screenshots, act on coordinates, handle auth/CAPTCHA via takeover, download files**. ChatGPT Voice/Dictation and Whisper-class local STT are expected. Apsis's current browser handles the *reading* half of research; its voice handles *none* of the input half. |

**Bottom line:** Keep the shell, the studios, the identity, and the safety posture. **Do not add a sixth studio.** Spend the next 6 weeks on G1→G5 in that order (P0, §5.1). Everything in P1/P2 is contingent on P0 shipping.

---

## 2. Apsis Reality Check — What Exists / What Is Stubbed / What Is Missing

*Audited 26 Nov 2026 against `src/`, `src-tauri/src/`, `package.json`, `Cargo.toml`, `SPEC.md`, `PRODUCT.md`, `DESIGN.md`, `BRANDING_AND_DESIGN_SYSTEM.md`. "Exists" = user-visible + wired end-to-end. "Stubbed" = UI or DB surface exists but backend is placeholder/no-op. "Missing" = no code path.*

### 2.1 What genuinely EXISTS and works

| Area | Evidence | Notes |
|---|---|---|
| **Multi-provider BYOK chat + streaming** | `providers/{anthropic,chatgpt_oauth,openai_compat,mock_studio}.rs`, `commands/mod.rs::send_chat_message`, `OnboardingModal.tsx`, `ModelPickerPopover.tsx` | 20-round tool loop, reasoning deltas, cancellation tokens, per-conversation single-flight. ChatGPT OAuth PKCE loopback is real. |
| **Split-pane + presence chrome** | `SplitPane.tsx`, `RightPaneSwitcher.tsx`, `AgentCursorOverlay.tsx`, `TelemetryBar.tsx`, `Titlebar.tsx` | Resizable split, AI cursor overlays per studio, streaming strata-wave. Strong craft. |
| **5 studios (human-editable)** | `DocsStudio.tsx` (TipTap+Yjs+comments+versions), `SlidesStudio.tsx` (thumbnails, overflow check, Present), `SheetsStudio.tsx` + `formulaEngine.ts` (SUM/AVERAGE/MIN/MAX/COUNT/ROUND/IF + formula bar), `DesignStudio.tsx` (zoom 35–150%, HTML/SVG export), `WhiteboardStudio.tsx` (Excalidraw, `.excalidraw`/SVG/PNG via `exportToBlob`) | Human editing works. **Agent editing does not** (see stubs). |
| **Watchable browser (read/click/type)** | `browser/mod.rs` (1,480 lines), `BrowserPane.tsx` (tabs, URL bar, Pause/Take-control flag, AI status pill) | SSRF-safe, cursor-overlay injections, multi-tab UI. Public URLs only. |
| **Inline widgets** | `WidgetRenderer.tsx`: Recharts bar/line/area/pie (sortable tables, "Open in Sheets"), Mermaid blocks. `ChatThread.tsx`: GFM/KaTeX/code copy. | Only `chart`+`table` specs; no maps/calculators/quizzes/OpenUI Lang (SPEC M4 overclaims). |
| **Office export** | `office/mod.rs`: `.docx` (block→OOXML), `.pptx` (slide master/layout/theme/notes), `.xlsx`/`csv` (formulas preserved as strings), `officecli` detection | Minimal-but-valid OOXML. No import, no images/charts/styles fidelity, no `.pdf`. |
| **Search + versions + comments (docs)** | SQLite FTS5 `messages_fts`, `search_workspace`, `artifact_versions` + restore, `artifact_comments` (anchor_text/body/resolved) | FTS5 only; no vector/semantic search. |
| **QA harness** | `scripts/ui-qa.mjs`, `qa/mod.rs` (port 9333 RPC), `APP_QA_MODE`, `.qa/*.png` snapshots, Mock Studio provider (3 models) | Real asset. Keep. |

### 2.2 What is STUBBED or PARTIAL (do not mistake for shipping)

| # | Surface | Stub evidence | Reality |
|---|---|---|---|
| S1 | **File attachments** | `HomeView.tsx:281` `disabled` + `title="File attachments are not available yet"` | No file dialog, no drag-drop, no `attachments` table, no ingestion. |
| S2 | **Voice dictation** | `HomeView.tsx:139-152` sets `dictating=true`, then `transcribeAudio("", "audio/webm")`; no `getUserMedia`/`MediaRecorder`/`Waveform` anywhere | Button toggles a flag and appends a canned/QA or cloud error string. No waveform, no VAD, no local STT. |
| S3 | **MCP hub** | `mcp/mod.rs` header: *"intentionally out of scope"*; `probe_mcp_server` only checks PATH/disk | No spawn, no handshake, no tool list, no LLM exposure. DB + IPC + store actions exist; **no React view renders them**. |
| S4 | **Scheduled tasks** | `scheduler/mod.rs`: ticker *"logs only"*; `run_task_now` creates a conversation + inserts first message; cron_expr stored verbatim, never parsed | No due-task evaluation, no background/headless run, no notifications, **no UI**. `create_scheduled_task` is callable but has no visible surface. |
| S5 | **Memory** | `memories` table + CRUD IPC + store, but `send_chat_message` never reads memories; no auto-extract; no citations | User-editable in theory, **inaccessible in practice** (no settings page). LLM is memory-blind. |
| S6 | **Docs AI drafting** | `stream_doc_draft` + `DOC_OUTLINE` fixed 4 sections; mock bodies canned; Ask box discards selection | Outline-first *pattern* exists; *free-form co-editing* does not. It always overwrites the doc with Abstract/Intro/Findings/Conclusion. |
| S7 | **Sheets depth** | `formulaEngine.ts` supports 7 functions; no VLOOKUP/INDEX/MATCH, no charts, no conditional formatting, no FortuneSheet/Univer (SPEC §2.3) | Usable mini-grid, not an Excel-class sheet. Agent `create_sheet` emits string cells only. |
| S8 | **Browser auth/downloads/vision** | `public_addresses()` blocks private IPs; no `screenshot`/`download`/`login` IPC; single child webview backs all tabs | Login-gated research, file downloads, and visual-layout reasoning all fail. |
| S9 | **ChatGPT OAuth refresh** | `chatgpt_oauth.rs` stores `refresh_token` type but streaming uses cached `access_token` secret | Long sessions risk silent 401s (verify before shipping P1 connectors that reuse this pattern). |
| S10 | **Design export** | `DesignStudio.handleExport` only `html`/`svg`; SPEC promised PNG/SVG/PDF | No raster/PDF path. |
| S11 | **Chat history growth** | `chat_history()` replays full history incl. prior tool exchanges (test `chat_history_replays_…` proves replay) | No truncation, no compaction, no token budget. Long threads will blow context + cost. |

### 2.3 What is COMPLETELY MISSING (no code path at all)

*Each item names the competitor that sets the expectation.*

- **Folder mount / local filesystem access** — Claude Cowork (explicit folder connect, read/write with approvals). Apsis has no `fs` plugin usage, no folder picker, no allowlist, no `project.path` ever set.
- **RAG / embeddings / knowledge base** — Claude Projects (30 MB/file, auto-RAG), ChatGPT Projects/GPT Knowledge, Cherry/Open WebUI/AnythingLLM/LibreChat/SurfSense/DeerFlow. Apsis: FTS5 over messages only.
- **OAuth connectors (Google Drive/Calendar, Slack, Notion, GitHub, Microsoft 365)** — Claude verified connectors + per-chat toggles; ChatGPT Plugins; LibreChat MCP-OAuth. Apsis: only ChatGPT LLM OAuth.
- **Skills / plugins / custom personas** — Claude Skills + Plugins (skills+connectors+subagents bundles), Goose Extensions Directory, ChatGPT custom instructions/GPTs. Apsis: single hardcoded `SYSTEM_PROMPT` in `agent_tools.rs`.
- **Code execution sandbox** — ChatGPT Code Interpreter (Python), DeerFlow sandboxed code, OpenHands/OpenManus sandbox. Apsis: none.
- **Subagents / parallel fan-out** — Goose `summon`, Cursor/Codex subagents, DeerFlow, ChatGPT Deep Research subquestions. Apsis: strictly sequential single loop.
- **Approval / permission gates** — Claude per-app approvals + blocklist, Nanobrowser Ask mode, ChatGPT Operator consequential-action confirms. Apsis: every tool auto-runs.
- **Image input (vision), image generation, audio/video understanding, TTS/voice mode** — all families. Apsis: text-only `UnifiedMessage`, no image blocks, no media pipeline.
- **Branching/forking, edit-and-resend, prompt library, chat export, slash commands** — Claude/ChatGPT/Cherry/LibreChat. Apsis ChatThread offers Copy/Regenerate only.
- **Auto-updates, crash recovery, audit log, at-rest encryption, single-instance, tray/minimize, notifications** — Tauri ecosystem + Claude/ChatGPT desktop expectations. Apsis: none (no `tauri-plugin-updater`, no `single-instance`, DB unencrypted at rest; only API keys in OS keyring).
- **Local LLM management (pull/list/delete, offline chat, local embeddings, local Whisper)** — Jan/Msty/Goose/Ollama UX. Apsis only *detects* Ollama/Strata; cannot pull/manage models or run offline.
- **Office import, PDF generation/readers, docx/pptx/xlsx round-trip fidelity, tracked changes, version diff UI** — Claude Docs/Slides, ChatGPT Work, GenOffice patterns in SPEC. Apsis exports only, minimally.
- **Whiteboard agent tool** — Excalidraw is human-only; `agent_tools.rs` has zero whiteboard/board tool.
- **Sites/published dashboards, team sync, cloud continuation** — ChatGPT Sites, Claude cloud Cowork, Manus Cloud Computer. Apsis is local-only (good for privacy; a gap for sharing/continuity).

---

## 3. Competitor Snapshots

### 3.1 Claude family — Cowork / Desktop / Artifacts / Computer Use / Chrome

| Product | What it is (as found) | Features to beat |
|---|---|---|
| **Claude Cowork** (research preview 12 Jan 2026; GA macOS+Windows 9 Apr 2026; Max-first then Pro/Max/Ultra) | Folder-based agentic cowork inside Claude Desktop; chat+Cowork unified into one interface; cloud tasks continue after Desktop closes (local-folder tasks need app open + awake) | **Folder mount** (explicit connect, read/write in-folder), **local file editing**, **scheduled tasks** (Scheduled → New task; cron + natural-language "set up a recurring task"), **plugins** (bundles of skills+connectors+subagents), **skills** (reusable "how to do X" instructions), **connectors** (see below), **artifacts** (side-by-side editable docs/decks/dashboards/tools), **computer use** (approved-app click/type/navigate; per-app approval then session-persistent; blocklist; **no sandbox** between Claude and approved apps — isolated code execution is separate), **memory** (account + per-project, separate from files; opt-out per project). |
| **Claude Desktop / Projects / Chat** | Projects with knowledge files + custom instructions + memory; context 200K/500K/1M by model | **Project knowledge**: 30 MB/file, no fixed count cap; auto-RAG near context limit (up to ~10× via excerpt retrieval). **Project instructions**: per-project rules/tone/workflow. **Project memory**: per-project, not verbatim transcript. **Chat search/memory** ("find the exact prompt I used about…"), **edit-and-resend branching** (versions/alternate reply — varies by surface; unified Cowork interface lost branching → workaround is new chat + paste summary). **Prompt reuse** via Skills/Project instructions (old Prompt Library retired). |
| **Claude Artifacts** (core + Live Artifacts; Cowork-era artifacts desktop+web; pre-19-Aug-2026 Live Artifacts desktop-only, not editable in place) | React/HTML prototypes + editable docs/decks/designs beside conversation | **Live preview**: React/HTML, test in panel, iterate by chat. **Docs**: comment on selection, direct edit, "Edit with Claude", **version history**, export **.docx**. **Slides**: comment on element, direct edit, export **.pptx** (no documented version history). **Design**: canvas comments, direct edit, export **.pptx** (no version history). Legacy artifacts: Download ≠ Office export (ask for .docx/.pptx). HTML export loses Claude calls/tools/saved data. |
| **Claude Computer Use (API + Cowork desktop)** | Screenshot→coordinate (`left_click[x,y]`)→type/scroll loop; OS Accessibility (click/type) + Screen Recording (screenshots) on macOS CLI | Screenshots + pixel clicks; per-app approval (not per-click once approved); prompt-injection screenshot checks (not a substitute for executor approval gates); sandboxing is **app's responsibility** (dedicated VM/container, least privilege). Cowork desktop use reaches files **outside** connected folders once app approved — powerful, requires trust. |
| **Claude in Chrome** (Desktop Chrome only, paid account, side panel) | Browser agent inside user's signed-in Chrome | Click/type/navigate/forms, upload/download, multi-tab compare across grouped tabs, scheduled recurring runs, saved shortcuts, workflow recording (classic panel only), manual-approval mode for sensitive tasks, Claude Code DevTools inspection (console/network/DOM). Complements — does not replace — Cowork computer use. |

**What Claude teaches Apsis:** (1) folder mount must be **explicit + allowlisted + approvable**, (2) artifacts need **comments + selection-scoped edits + version history + real Office export**, (3) computer use needs **per-app approval + takeover + screenshot grounding**, (4) projects need **instructions + knowledge + memory as three separate layers**.

### 3.2 ChatGPT family — Work / Canvas / Operator / Deep Research / Projects / Connectors / Codex

| Product | What it is (as found) | Features to beat |
|---|---|---|
| **ChatGPT Work** (branded 9 Jul 2026; successor to 2025 ChatGPT agent; old agent mode retired) | Multi-step jobs → finished editable deliverables | **Scheduled tasks**: once/recurring/monitor-for-change; Gmail/Slack/GitHub event triggers on eligible accounts. **Connectors/Plugins**: Google Drive, Slack, etc. w/ per-app permissions. **Sites**: dashboard/report/lightweight app → shareable site + Site automations (Automations → schedule). **Spreadsheets**: create/edit files or Google Sheets via Drive connector; Excel/Sheets sidebar. **Docs/decks**: long drafts → full-screen writing editor; Work for finished files. |
| **Canvas (2024) → writing blocks (2026)** | Canvas *retired*; replaced by editable writing/code blocks with undo/redo for recent AI edits | Historical Canvas: side-by-side editor, highlight→revise, **Add final polish**, **Change reading level**. Current blocks: type directly, select passage → revise only that part, undo/redo. **No built-in "Show changes" diff view** — prompt for `~~strike~~`/`**bold**` comparison. *Lesson: even OpenAI ships selection-revise + undo/redo before diff views; Apsis should ship selection-revise first.* |
| **Operator (Jan 2025) → ChatGPT agent (Jul 2025) → cloud browser** | Own browser: click/type/scroll/forms | **Takeover checkpoints**: CAPTCHA/sign-in → user takes control (takeover link); **consequential-action approval**: payment/booking/etc. → review + confirm *distinct from site-access permission*. Site-blocked → open in own browser. Never paste passwords/codes into chat. |
| **Deep Research (Feb 2025; still selectable in tools menu after agent merge)** | Multi-source investigation → structured report + Sources + downloadable Markdown/Word/PDF | Breaks question into subquestions, synthesizes across threads (vendor doesn't specify parallel vs. subagent). Formal bibliography on request (APA/Chicago/IEEE); DOIs/stable URLs. **Citation expectation**: inline claims with sources; report for download. |
| **Projects / Memory / Custom GPTs** | Projects = ongoing work across chats; GPTs = repeatable behavior + Knowledge files | **Project files**: add once, shared context (Free 5/project; Plus/Go/Edu 25; Pro/Business/Enterprise 40). **Project instructions**: `⋯ → Project settings`, project-only, override global. **Project-only memory**: same-project chats only; per-GPT memory off (fresh conversation). Custom GPT creation retiring 11 Dec 2026. |
| **Code Interpreter / Data Analysis** | Python sandbox on uploaded files | CSV/Excel/JSON analyze, missing-value flagging, monthly rollups, bar/line/pie/scatter charts (downloadable PNG), cleaned CSV out; **no external web/API from sandbox**; show code + assumptions for review. |
| **Voice / Dictation / TTS** | Live voice (interruptible), mic dictation (editable text), TTS readback | Live Voice (Advanced/Standard retiring 11 Dec 2026); dictation = speech→editable text (live transcription rolled out Nov 2026); TTS is separate read-aloud. Web Speech API is a *developer* API, not a ChatGPT setting. |
| **Codex** | Coding agent (desktop/CLI/IDE) | Default-on subagents with parallel delegation; `/status` (context + rate limits), `/compact` (summarize to free context); `/usage` dashboards for spend. |

**What ChatGPT teaches Apsis:** (1) **separate the approval to *access* a site from approval to *act***, (2) **takeover is a first-class checkpoint**, (3) data jobs need **sandboxed Python with visible code**, (4) research jobs need **inline citations + downloadable report + bibliography**, (5) **context/compaction/cost surfaces** (`/status`, `/compact`, usage) are table stakes for agents.

### 3.3 Open-source cowork / desktop / browser agents (GitHub)

| App (license / form) | Cowork value to steal or avoid | Feature highlights (as found) |
|---|---|---|
| **Cherry Studio** (AGPL-3.0 — *clean-room inspiration only, never copy code*) | Provider UX, MCP + knowledge base as desktop defaults | Electron desktop (Win/macOS/Linux); BYOK + Ollama/LM Studio local LLMs; **MCP**: Settings→MCP Server, per-chat enable; **Knowledge base (RAG)**: PDFs/Word/sheets/Markdown + embedding model, no MCP needed; capability badges (vision/reasoning/tools). *Apsis already avoids AGPL correctly — keep doing so.* |
| **Open WebUI** (BSD) | Workspace Knowledge + retrieval tuning | Self-host/Docker; chat + Workspace Knowledge bases; full-text / hybrid / rerank; **MCP**: native Streamable HTTP, stdio via MCPO/Tether proxy; files per-chat or shared knowledge. |
| **AnythingLLM** (MIT) | Desktop single-user doc Q&A | Desktop + Docker; chat attachments (full-text, per-thread) vs. **workspace embed** (cross-chat searchable); **MCP**: stdio/SSE/Streamable HTTP (Desktop/Docker; not Cloud). |
| **LibreChat** (MIT) | RAG API + agent knowledge + MCP-OAuth | Docker self-host; "Upload as Text" vs. "Upload for File Search" (RAG API + PostgreSQL/pgvector); agents with knowledge bases; **MCP**: remote Streamable HTTP/SSE in UI + OAuth, stdio/WebSocket via yaml. |
| **Jan / Msty** (AGPL/MIT-ish; local-first) | Local LLM UX | Jan: 545 MB Win / 111 MB Mac dmg, 8 GB min / 16 GB rec; Ollama-class local inference + model manager. Msty: ~228 MB Win, Apple Silicon/Intel builds, hardware-matched model pick. *Apsis: match the manager UX, beat the footprint.* |
| **Goose (Block)** (Apache-2.0) | **Extensions Directory + Summon subagents** | Desktop + CLI; **MCP marketplace** (directory + custom extension); **subagents**: built-in `summon`, plain-language delegation ("have two subagents review in parallel…"), per-subagent extension scoping; local-inference memory sizing. **Closest OSS model for Apsis P1.** |
| **OpenHands** (MIT) | Coding-agent + browser in one session | Software-agent SDK: configurable `browser_use` tools + coding/workspace tools; edit app → check in browser same session. Heavier/server-oriented than Apsis's desktop scope. |
| **Browser-Use / Nanobrowser / Skyvern / Stagehand** (MIT/Apache) | Browser-agent patterns | Browser-Use: goal→agent-chosen steps, local lib or hosted cloud browsers. Nanobrowser: **signed-in Chrome/Edge**, Ask mode (approval before submit/send/delete/upload), CSV/MD export, local/cloud models. Skyvern: no-code workflow builder + Playwright SDK (loops/conditionals; invoice-download class). Stagehand: `act`/`extract`/`observe`/`agent` SDK, local or Browserbase. *Apsis lesson: adopt Ask-mode + extract/observe; skip cloud-browser dependency.* |
| **Bytebot** (Apache-2.0; repo archived 7 Mar 2026) | Full-desktop takeover reference | Docker Linux desktop, natural-language app control, live view + manual takeover, file uploads, persistent env. *Shows the ceiling (and cost) of full-desktop computer use; Apsis should not chase this first.* |
| **OpenManus** (MIT) | Sandbox + browser automation baseline | Python CLI agent, browser automation, sandbox tooling; no native desktop client / screen-app control documented. |
| **Suna → Kortix CompanyOS** (Apache-2.0) | Skills/memory/connectors in one repo | Desktop on macOS/Win/Linux; isolated cloud sessions + take-over-able live desktop; **connect own machine** w/ separate filesystem/shell/screen grants; git-owned skills/memory/connectors. |
| **Agent-TARS / UI-TARS Desktop (ByteDance)** (Apache) | Vision-first desktop control | Agent-TARS: CLI+web UI, browser+MCP tools. UI-TARS Desktop: native macOS/Win, **vision-model-required** mouse/keyboard automation (single-monitor quick start). |
| **DeerFlow 2.0** (MIT) | Research subagents + memory + sandboxed code | Self-host web UI; research/multi-step workflows, **subagents, memory, workspace files, sandboxed execution**; page capture (not desktop driving). |
| **SurfSense** (Apache-2.0) | Local-first NotebookLM-style research | Win/macOS (Apple Silicon)/Linux desktop; **cited answers from your files**, slides/quizzes/podcasts, edit-as-copy, **offline local model**; legacy self-host + connectors separate. |

**OSS synthesis:** The winning pattern is **MCP + RAG + subagents + sandbox + approvals** (Goose/DeerFlow/LibreChat) with **local-first desktop UX** (Jan/Msty/SurfSense). No OSS app combines studios + browser + files + sandbox + MCP the way Apsis *could* — that combination, if P0 ships, is the moat.

---

## 4. Full Feature-by-Feature Matrix

*Legend: ✅ Has (wired, user-visible) · 🟡 Partial/stubbed · ❌ Missing. "OSS top" = best-in-class open-source reference, not every app.*

### Category 1 — File Attachments, Local Folder Access & Workspace Context

| Feature | Apsis | Claude Cowork/Desktop/Projects | ChatGPT Work/Projects/Code Interpreter | OSS Top (Cherry/Open WebUI/AnythingLLM/LibreChat/SurfSense) |
|---|---|---|---|---|
| Drag-drop / paste / dialog attach (PDF/DOCX/CSV/images/code) | ❌ Button disabled (`HomeView.tsx`); zero ingestion code | ✅ Uploads (chat + project); 30 MB/file; drag-drop | ✅ Uploads to chats/Projects; project file caps by tier (5/25/40) | ✅ All support; LibreChat Text-vs-Search upload choice |
| Local folder mount + read/write with approve | ❌ No fs scope, no picker, `project.path` never set | ✅ Cowork folder connect; per-folder allow; cloud runs lose local access when closed | 🟡 Via Drive connector + file downloads (no direct OS folder mount) | 🟡 AnythingLLM/Open WebUI ingest folders via workspace paths; Goose/Kortix filesystem grants |
| Project knowledge base (shared across chats) | ❌ Projects = name+color only | ✅ Knowledge files + auto-RAG (~10× via excerpts) | ✅ Project files as shared context | ✅ Workspace Knowledge (Open WebUI), workspace embed (AnythingLLM), RAG API (LibreChat) |
| RAG retrieval (embeddings + vector search) | ❌ FTS5 over messages only | ✅ Auto-RAG near context limit | ✅ Knowledge retrieval (GPT Knowledge, project files) | ✅ Embedding models; hybrid/rerank (Open WebUI) |
| File context surfacing (citations to source file/page) | ❌ | 🟡 Implicit (excerpts); name file to ground | 🟡 "Sources used" for Deep Research; Data Analysis shows code | ✅ SurfSense cited file answers; Cherry KB passages |
| Office/PDF import (open .docx/.xlsx/.pptx/.pdf) | ❌ Export-only; no importers | ✅ Open Office files directly (Docs/Slides) | ✅ Open/edit doc/sheet/deck files; Excel/Sheets sidebar | 🟡 Cherry KB indexes Office formats; LibreChat RAG ingests; AionUi preview reference |

**Apsis verdict:** 🔴 ** Existential gap (G1).** This is the entire first impression of a cowork app. Competitors all lead here; Apsis cannot demo it.

### Category 2 — Live Browser & Computer Use

| Feature | Apsis | Claude (Cowork Computer Use + in Chrome) | ChatGPT (Operator → agent/cloud browser) | OSS Top (Browser-Use/Nanobrowser/Skyvern/Stagehand/OpenHands/UI-TARS) |
|---|---|---|---|---|
| Watchable in-app browser (no hijack of user's browser) | ✅ Child WebView2 + tab chrome + AI cursor + Pause flag | 🟡 In-Chrome inside real browser (by design); Cowork desktop separate | ❌ Cloud browser (takeover link) | 🟡 Nanobrowser in signed-in Chrome; Browser-Use/Stagehand local or cloud; Bytebot Docker desktop |
| DOM + a11y refs (token-efficient, no vision needed) | ✅ Numbered refs, 50-element cap, viewport+body text caps | 🟡 Screenshot-first (API coordinates) + DOM via Chrome Code path | 🟡 Screenshot/DOM hybrid (undocumented mix) | ✅ Stagehand observe/extract; Browser-Use; Skyvern Playwright |
| Vision/screenshots + coordinate clicks | ❌ No screenshot IPC; no coordinate tool | ✅ Screenshots + `left_click[x,y]`; Screen Recording perm | ✅ Vision grounding in cloud browser | ✅ UI-TARS vision required; Browser-Use cloud browsers; OpenHands browser_use |
| Auth/cookies/login persistence | 🟡 Isolated profile exists; **no login flow, no public-only bypass** — private hosts SSRF-blocked | ✅ Signed-in Chrome session; Cowork approved-app logins | ✅ Takeover for sign-in; session in cloud browser | ✅ Nanobrowser signed-in; Skyvern credential flows |
| Human takeover (AI yields) | 🟡 `aiPaused` local flag only; **Rust loop keeps running**; no hard-stop | ✅ Stop session / block app; manual-approval mode | ✅ Takeover link; "Let me take over" | ✅ Bytebot/Kortix desktop takeover; Nanobrowser Ask/pause |
| Multi-tab agent control | 🟡 Tabs are UI tabs over **one** webview; agent sees only active page | ✅ Grouped-tab compare (Chrome) | 🟡 Single cloud-browser task | ✅ Nanobrowser multi-tab; Skyvern workflow tabs |
| Downloads/uploads | ❌ No download handling; no upload tool | ✅ Upload/download (Chrome) | 🟡 Download reports (Deep Research); browser uploads limited | ✅ Nanobrowser; Browser-Use |
| CAPTCHA / consequential checkpoints | ❌ No detection, no approval card | 🟡 Manual-approval mode; injection checks (≠ executor gate) | ✅ CAPTCHA→takeover; payment/booking→confirm (distinct from access) | 🟡 Nanobrowser Ask before submit/send/delete/upload |
| Public-research safety (SSRF, sandbox) | ✅ Best-in-class: public-only, redirect re-pin, sanitization | 🟡 No sandbox (Cowork desktop); VM guidance for API | 🟡 Cloud isolation (opaque) | 🟡 Varies; Bytebot containerized |

**Apsis verdict:** 🟡 **Strong research-reader, not a computer-use agent.** The safety posture is a genuine lead (especially vs. Claude's no-sandbox desktop use), but the feature set is 5 tools (open/read, scroll, click, type, highlight) with no vision, no login, no downloads, no hard-stop. Fix order: hard-stop + approval card → downloads → auth-cookie persistence → screenshot+coordinate as opt-in.

### Category 3 — Inline Co-Editing & Studio Depth

| Feature | Apsis | Claude Artifacts (Docs/Slides/Design) | ChatGPT (Canvas→writing blocks, Work) | OSS Top (FortuneSheet/Univer/TipTap/Excalidraw ecosystems) |
|---|---|---|---|---|
| Real-time streaming into doc with AI caret | 🟡 Outline streaming into **fixed 4-section** doc + carousel?; Yjs present but AI overwrites via DB update | ✅ Streams into Docs/Slides/Design | ✅ Streaming into writing blocks | 🟡 LibreChat/OnlyOffice-class collab (self-host) |
| Agent edits **existing** artifact (patch, not create-only) | ❌ Tools are create-only; no `doc_patch`/`slide_edit`/`sheet_set_cells` | ✅ "Edit with Claude" on selection; resume artifact edits | ✅ Highlight passage → revise only that part | 🟡 Varies; konkret editing varies by app |
| Inline selection → "Ask to rewrite" | 🟡 Docs Ask box exists but **discards selection anchor** (sends prompt only) | ✅ Highlight → Edit with Claude | ✅ Select → revise; undo/redo recent edits | 🟡 Cherry inline edit hints |
| Diff highlights / Accept-Reject (Suggesting mode) | ❌ No diff model, no tracked insertions | 🟡 Comments + edits; no documented accept/reject diff | ❌ Writing blocks lack built-in Show-changes (prompt for `~~`/`**`) | 🟡 Tracked-changes UX (GenOffice reference pattern) |
| Inline comments (anchored, threaded, resolvable) | 🟡 Docs comments CRUD + anchor_text; **not anchored to Yjs position**, no agent-action on thread | ✅ Comment on text/slide/canvas element | 🟡 Block-level comments limited | 🟡 Excalidraw comments (external) |
| Version history + restore | ✅ `artifact_versions` + restore (all kinds) | ✅ Docs yes; Slides/Design not documented | 🟡 Undo/redo (blocks); file version via Drive | ✅ LibreChat/OnlyOffice histories |
| Charts / images / tables inside studios | 🟡 Sheets no charts; Slides HTML can embed charts only if model supplies HTML; Design HTML/SVG only | ✅ Editable slides/designs with visuals | ✅ Sheets charts + Sites renders | ✅ FortuneSheet/Univer charts; Excalidraw images |
| Real .docx/.pptx/.xlsx/.pdf fidelity | 🟡 Minimal OOXML (text boxes, no images/styles/charts); **no import, no PDF** | ✅ .docx/.pptx export; open Office directly | ✅ Editable Office files; PDF reports | 🟡 LibreChat exports; OfficeCLI (licensed borrow) |

**Apsis verdict:** 🔴 ** Breadth without depth.** The five studios *look* competitive in screenshots; the agent workflow ("fix paragraph 3, keep the rest") is impossible. Selection-scoped patch + diff/accept is the single highest-leverage studio investment after files.

### Category 4 — Code Execution / Data Analysis Sandbox

| Feature | Apsis | Claude | ChatGPT | OSS Top |
|---|---|---|---|---|
| Python/JS execution (real charts from data) | ❌ No interpreter, no `execute_code` tool, no sidecar | 🟡 Isolated code execution (Cowork) separate from desktop use | ✅ Code Interpreter Python sandbox | ✅ DeerFlow sandboxed code; OpenHands/OpenManus sandbox; LibreChat code exec |
| CSV/Excel analysis (clean, pivot, stats) | ❌ No ingestion, no analysis | 🟡 Via artifacts/files | ✅ Flag missing, monthly rollups, cleaned CSV out | ✅ Open WebUI/LibreChat code tools |
| Data cleaning + downloadable outputs | ❌ | 🟡 | ✅ Cleaned CSV + PNG charts | ✅ Varies |
| PDF generation from analysis/report | ❌ No PDF engine | 🟡 Via Office export | ✅ PDF report download | 🟡 WeasyPrint/Playwright Chromium paths |
| Sandbox isolation (no net, FS allowlist, kill-switch) | ❌ N/A | 🟡 Separate feature (docs detail limited) | ✅ No external web/API from sandbox; visible code | ✅ DeerFlow sandbox; LobsterAI privilege boundary (reference) |

**Apsis verdict:** 🔴 ** Entire category missing.** Apsis's Recharts widgets are *display-only* (model must hand-compute numbers). ChatGPT's "upload CSV → Python regenerates numbers → chart" loop has no Apsis equivalent. See §5.2 for sidecar design that preserves the Tauri footprint.

### Category 5 — Agent Architecture & Reliability

| Feature | Apsis | Claude | ChatGPT/Codex | OSS Top (Goose/Cursor/DeerFlow) |
|---|---|---|---|---|
| Multi-step planning + tool loop | 🟡 20-round sequential loop; no explicit planner/task graph | ✅ Cowork tasks (opaque planner) | ✅ Agent Work + Codex tasks | ✅ Goose recipes; DeerFlow workflows |
| Self-verification (render-check, overflow, source check) | 🟡 Slides overflow check (human-view only); `officecli` detection without preview; no agent re-check loop | 🟡 | 🟡 Deep Research citation verification (prompt-level) | 🟡 Varies |
| Subagents / parallelism | ❌ Single loop; tool calls sequential per round | 🟡 Plugins include subagents; Cowork orchestration opaque | ✅ Codex default subagents; Deep Research subquestions (parallel undisclosed) | ✅ Goose `summon`; Cursor subagents+worktrees; DeerFlow |
| Tool error recovery (retry, fallback, repair) | 🟡 `ToolResult::error` returned to model; no retry/backoff, no schema repair beyond Strata doc | 🟡 | 🟡 | 🟡 Varies |
| Context compaction / summarization | ❌ Full replay; no budget, no `/compact` | 🟡 Auto (service-internal) | ✅ Codex `/compact`; Cursor `/summarize` | 🟡 Goose context mgmt varies |
| Approval / permission gates (Allow/Allow-project/Deny) | ❌ Every tool auto-runs; SPEC §5.9 promises cards | ✅ Per-app approval; manual-approval mode | ✅ Access vs. action approvals; Operator confirms | ✅ Nanobrowser Ask; Goose extension scoping |
| Cost / token tracking | ❌ No usage columns, no per-message meter | 🟡 Subscription windows (opaque) | ✅ `/status`, `/usage`, dashboards | ✅ Cursor/Codex/Devin usage surfaces |

**Apsis verdict:** 🔴 ** Reliability debt.** The loop is correct as far as it goes (cancellation, single-flight, tool replay for continuity), but it is a *demo loop*, not a *cowork loop*: one agent, no retries, no compaction, no approvals, no meter. Adding shells/filesystems without gates would be unsafe.

### Category 6 — Connectors, MCP & Integrations

| Feature | Apsis | Claude | ChatGPT | OSS Top |
|---|---|---|---|---|
| 1-click MCP catalog / Extensions Directory | ❌ DB rows + PATH probe only; **no UI, no spawn, no tools** | ✅ Marketplace: Connectors + Plugins directory | ✅ Plugins directory (Drive, Slack, …) | ✅ Goose Extensions Directory; Cherry MCP settings; LibreChat MCP UI |
| MCP transports (stdio/SSE/Streamable HTTP) + tool surfacing to LLM | ❌ `rmcp` not in Cargo; tools never offered to model | ✅ Remote + local desktop extensions; custom MCP via Connectors→Add→Custom | ✅ Plugin tools; MCP-OAuth in LibreChat head-to-head | ✅ AnythingLLM stdio/SSE/HTTP; LibreChat HTTP/SSE + stdio; Open WebUI HTTP (+MCPO) |
| OAuth connectors (Drive/Calendar/Slack/Notion/GitHub/365) | ❌ Only ChatGPT LLM OAuth (PKCE loopback reusable pattern) | ✅ Verified: Drive, Calendar, Slack, Notion, 365; per-chat toggles; admin approval | ✅ Drive/Slack/Gmail/GitHub event triggers + Plugins | 🟡 LibreChat MCP-OAuth; Cherry MCP per-server auth |
| Local CLI/shell tool with approval | ❌ No shell tool, no command runner | 🟡 Cowork computer-use covers native apps; no generic shell tool exposed | 🟡 Codex shell (dev surface) | ✅ Goose shell/terminal extensions; OpenHands workspace shell |
| Custom MCP (paste `mcp.json` / arbitrary server) | 🟡 Fields exist (`command`/`args_json`/`env_json`) but never executed | ✅ Bring-your-own OAuth client when server requires | ✅ | ✅ All top OSS apps |

**Apsis verdict:** 🔴 ** Vaporware M6.** The tables, IPC, and store slices are done; the *client* is not. This is the most misaligned surface vs. SPEC — it photographs as shipped (`.qa/m6-plugins-memory.png` exists) while being functionally absent. Roadmap §5.1 either wires it or hides it.

### Category 7 — Projects, Memory & Personalization

| Feature | Apsis | Claude | ChatGPT | OSS Top |
|---|---|---|---|---|
| Project-scoped system prompts / instructions | ❌ `Project` has no `instructions` column; system prompt is global constant | ✅ Project instructions (per-project rules/tone) | ✅ Project settings override global | ✅ Custom GPT instructions; LibreChat agents |
| Project knowledge files (see Cat.1) | ❌ | ✅ | ✅ | ✅ |
| Auto-extracted memory with citations | ❌ Manual CRUD only, no extraction, no injection, no citations | 🟡 Project/account memory (not verbatim; no published caps) | 🟡 Saved memory + project-only memory (Aug 2025) | 🟡 Hermes-class memory patterns (reference); DeerFlow memory |
| Custom personas / skills | ❌ No personas, no skill files | ✅ Skills (reusable how-to) + Plugins; personalization settings | ✅ Custom instructions; GPTs (retiring Dec 2026) | ✅ Goose recipes/subagent scoping; Kortix skills |

**Apsis verdict:** 🔴 ** Projects are bookmarks, memory is invisible.** `send_chat_message` accepts `system_prompt` override but HomeView/ChatThread never pass project instructions (grep: zero callers), and `list_memories` is never called outside IPC/store. A user who "remembers" something has nowhere to see it.

### Category 8 — Deep Research & Citations

| Feature | Apsis | Claude | ChatGPT | OSS Top |
|---|---|---|---|---|
| Parallel web search fan-out | 🟡 One `web_search` (3 APIs joined) per tool call; 12 s timeout; model paced to 1–2 calls by prompt | 🟡 Opaque | 🟡 Subquestion threads (parallel undisclosed) | 🟡 DeerFlow multi-step research |
| PDF / academic parsing (full-text) | ❌ Crossref metadata only; browser reads public HTML, caps 6k chars/viewport | 🟡 | 🟡 Deep Research browses; PDF parsing via uploads/Code Interpreter | ✅ SurfSense file-grounded research; Cherry KB PDF index |
| Verifiable inline citations | ❌ System prompt *asks* for citations; no citation renderer, no source panel | 🟡 Citations in artifacts/docs (UX varies) | ✅ Sources used; download Markdown/Word/PDF | ✅ SurfSense cited answers |
| Bibliography management (APA/Chicago/IEEE, DOI dedupe) | ❌ | 🟡 | ✅ On-request bibliography + DOI/URL links | 🟡 Varies |
| Research report as artifact (downloadable, structured) | 🟡 `create_doc` APA template via prompt only; no dedicated mode | 🟡 Artifact docs | ✅ Deep Research report object | 🟡 SurfSense slides/quizzes/podcasts from sources |

**Apsis verdict:** 🟡 ** Honest lite-research, not Deep Research.** The Crossref+DDG+Wikipedia + live-browser-read stack is *more verifiable* than a pure LLM guess (good anti-hallucination posture, explicit "never invent DOIs" in the system prompt), but it is paced to ≤5 browser actions and has no parallel fan-out, no PDF pipeline, no citation UI, no bibliography. It cannot be called Deep Research without embarrassment.

### Category 9 — Multimodal Input & Output

| Feature | Apsis | Claude | ChatGPT | OSS Top |
|---|---|---|---|---|
| Vision: image paste / drag / analysis | ❌ `UnifiedMessage` is text-only; providers never receive images | ✅ Vision models | ✅ Vision + image input | ✅ Cherry vision badge; LibreChat multimodal |
| Voice dictation (real mic → text) | ❌ Empty-string call; no `getUserMedia`/`MediaRecorder` | 🟡 Voice input (desktop varies) | ✅ Dictation (editable text) + live transcription | 🟡 Varies; Whisper local in Jan-class stacks |
| Voice mode (two-way, interruptible) + TTS readback | ❌ | 🟡 | ✅ Live Voice (interruptible); separate TTS | 🟡 SurfSense podcast generation |
| Audio/video understanding | ❌ | 🟡 | 🟡 (transcription of uploads) | 🟡 |
| Image generation | ❌ No image tool/provider | 🟡 Artifact SVGs/HTML (no raster gen in core) | ✅ Image generation | 🟡 SurfSense visual generation (slides) |

**Apsis verdict:** 🔴 ** Text-only app in a multimodal category.** ChatThread/WidgetRenderer prove Apsis can *render* images/Mermaid; it cannot *receive* or *produce* them. The `transcribe_audio` Rust backend is actually ready for cloud Whisper (multipart `whisper-1` to OpenAI-compatible `/audio/transcriptions`) — the frontend just never records. Wire it (P0) before adding local Whisper (P1).

### Category 10 — Automation, Workflows & Scheduled Tasks

| Feature | Apsis | Claude | ChatGPT | OSS Top |
|---|---|---|---|---|
| Cron / natural-language scheduling | 🟡 Table + `cron_expr` stored; **never evaluated**; ticker logs only | ✅ Scheduled → New task; "set up a recurring task" in chat | ✅ Scheduled: once/recurring/monitor; event triggers (Gmail/Slack/GitHub) | 🟡 Goose schedules; OpenHands cron patterns |
| Background runs (headless, while closed/minimized) | ❌ `run_task_now` = new conversation; needs UI open; no tray job | ✅ Cloud runs continue after Desktop closes; local-file tasks need awake+open | ✅ Cloud scheduled runs | 🟡 Server self-host runs; Manus Cloud Computer |
| Reusable prompt templates / workflows | ❌ No templates, no slash commands, no recipes | ✅ Skills + Plugins; prompt reuse via instructions | ✅ GPTs (retiring) → Work workflows; Sites automations | ✅ Goose recipes/extensions; Skyvern workflows |
| Notifications (run complete, approvals) | ❌ In-app toasts only; no OS notifications, no tray | 🟡 | 🟡 | 🟡 |
| Event / webhook triggers | ❌ | ❌ ( Cowork is schedule/manual ) | ✅ Gmail/Slack/GitHub events (eligible) | 🟡 |

**Apsis verdict:** 🔴 ** Scheduled = spreadsheet, not scheduler.** Same pattern as MCP/memory: schema + IPC without engine or UI. P0 must either implement due-task evaluation + headless execution or remove the surface from marketing/`.qa` so nobody mistakes it for shipped.

### Category 11 — Chat UX & Ergonomics

| Feature | Apsis | Claude | ChatGPT | OSS Top |
|---|---|---|---|---|
| Branching / forking conversations | ❌ No branch table, no fork IPC | 🟡 Edit-and-resend versions (Chat) / new-chat workaround (unified Cowork) | 🟡 Versions + new-chat forks | ✅ LibreChat forks; Cherry branches |
| Edit & resend earlier messages | ❌ `update_conversation` edits title/pinned only; messages immutable | ✅ Edit + resend creates alternate version | ✅ Edit prompt + regenerate | ✅ LibreChat/Cherry edit-resend |
| Message / chat search | 🟡 FTS5 `search_workspace` + Command Palette search (messages only) | ✅ "Find the exact prompt…" + in-project search | ✅ Search chats | ✅ LibreChat search; Open WebUI |
| Prompt library / templates | ❌ No library | 🟡 Skills/Project instructions (library retired) | 🟡 GPTs/templates | ✅ Cherry prompts; Goose recipes |
| Keyboard-first (palette, shortcuts, focus trap) | ✅ `Ctrl+K` palette (grouped, ↑↓Home/End↵Esc), `Ctrl+N`/`B`/`.`, focus traps, `data-testid` QA hooks — **best here** | 🟡 | 🟡 | 🟡 Varies |
| Export chat (Markdown/PDF/share) | ❌ Export exists only for *artifacts* | 🟡 Artifact export; chat share varies | 🟡 Report download | ✅ LibreChat export; Cherry share |
| Token/effort surfacing in composer | 🟡 Effort pill (`low/medium/high/auto`) + model picker; **no token/cost counts** | 🟡 | ✅ `/status` cost/context | ✅ Cursor/Codex usage |

**Apsis verdict:** 🟡 ** Keyboard + palette lead, conversation-model trails.** Apsis wins the *chrome* (palette, traps, testids, polish) and loses the *conversation* (no branch/edit/export/library). Competitors' branching is itself mediocre (Claude lost it in unification) — a well-built branch tree would be a cheap differentiator (§5.1).

### Category 12 — Desktop Craft, Speed, Offline & Security

| Feature | Apsis | Claude Desktop | ChatGPT Desktop | OSS Top |
|---|---|---|---|---|
| Installer size / startup / idle RAM | 🟢 Tauri/WebView2, 16 MB `dist`, lazy studios; **cold-start/RAM unmeasured** (no telemetry) | 🟡 Electron-class (undisclosed) | 🟡 Electron-class | 🔴 Electron/Docker (Cherry ~250 MB class; Jan 545 MB Win; Goose 156 MB; Open WebUI Docker) |
| Local LLM UX (Ollama/Strata detect, pull, offline) | 🟡 Auto-probe + provider rows; **no pull/manage/offline-run** | ❌ Cloud-only | ❌ Cloud-only | ✅ Jan/Msty model managers; Cherry Ollama/LM Studio docs |
| Encrypted vault (keys) + at-rest DB encryption | 🟡 Keys in OS keyring (chunked, excellent); **SQLite unencrypted**, exports plaintext | 🟡 Cloud sync (opaque) | 🟡 Cloud sync | 🟡 Varies; LobsterAI boundary pattern (reference) |
| Audit log (tool calls, exports, approvals) | 🟡 `tool_calls_json` persisted per message (closer than most); no filterable log view | 🟡 | 🟡 | 🟡 Varies |
| Auto-updates | ❌ No `tauri-plugin-updater`, no update UI/check | ✅ Managed updates | ✅ Managed updates | 🟡 Electron updater (Cherry) |
| Crash recovery (draft autosave, session restore) | 🟡 Artifacts autosave to SQLite; **no draft buffer, no crash banner, no single-instance** | 🟡 Cloud history restores | 🟡 Cloud history restores | 🟡 Varies |
| Offline mode | ❌ Cloud providers required (Mock Studio aside); no offline banner | ❌ | ❌ | ✅ Jan offline (local models); SurfSense offline |

**Apsis verdict:** 🟢 ** Architectural lead, operational lag.** The Tauri/Rust/keyring foundation is the right bet and already beats Electron/Docker footprints. The missing updater/recovery/encryption/offline pieces are standard Tauri-plugin work, not research problems. Ship them in P0/P1 so the footprint lead is not squandered.

---

## 5. Prioritized Roadmap

*Principle: earn the right to be called "Cowork" before chasing "Computer Use." P0 = table stakes (without these Apsis is a polished chat shell). P1 = differentiators (why pick Apsis over Claude/ChatGPT/free OSS). P2 = moonshots (only after P0+P1). Every item names the Tauri v2 + Rust + React 19 implementation.*

### 5.1 P0 — Must-have table stakes (0–6 weeks, in this order)

| # | P0 item (table stakes) | Why (competitor anchor) | Concrete implementation for Apsis stack |
|---|---|---|---|
| **P0-1** | **File attachments + drag-drop + ingestion** (PDF/TXT/MD/DOCX/XLSX/CSV/PNG-JPG) | Claude uploads; ChatGPT uploads/Projects; every OSS app | Frontend: `tauri-plugin-dialog` + `tauri-plugin-fs` + drag-drop overlay on composer/`HomeView` + `SplitPane`; React: attachment chips with remove; Rust: new `attachments` table (`id,conversation_id,project_id,kind,filename,path,extracted_text,token_est,created_at`); crates: `lopdf` (PDF text) or embed `pdf-extract`, `zip` (already present) + pure-Rust OOXML text extract (reuse `office/mod.rs` parsers), `image` crate for vision blocks; IPC: `attach_file`, `list_attachments`, `remove_attachment`; pass extracted text as `UnifiedMessage` context (truncate + note). Re-enable the disabled button. |
| **P0-2** | **Project knowledge + hybrid RAG** | Claude Project auto-RAG; Cherry/Open WebUI/LibreChat KB | Tables: `knowledge_files` + `knowledge_chunks` (+ `sqlite-vec` `vec0` embed column; `rusqlite` `bundled` already — add `sqlite-vec` via `rusqlite-vec` or `libsqlite3-sys` bundled-vec); embeddings: BYOK OpenAI-compatible `/embeddings` via existing provider keys (no local model required day-1), cache in `embed_cache`; retrieval: FTS5 (exists) + vector top-k → merge → inject as ranked `## Project knowledge` system section in `send_chat_message`; UI: Project view gains Files tab (upload/list/delete) in `WorkspaceViews.tsx`. |
| **P0-3** | **Wire or cut M6: MCP / Memory / Scheduled UI + engine** | SPEC M6 promises; Claude/ChatGPT all ship these | **Option A (wire, recommended):** Settings modal gains tabs (Providers/Memory/MCP/Scheduled) rendering existing IPC (`list_memories`, `list_mcp_servers`, `list_scheduled_tasks`); Memory: inject top memories into system prompt in `send_chat_message`; MCP: add `rmcp` crate, `McpManager` (`tokio::process` stdio spawn, SSE/Streamable HTTP via `reqwest`), expose MCP tools as `ToolDefinition`s in `agent_tools::definitions()`, `probe_mcp_server` does real `initialize`+`tools/list`; Scheduler: replace ticker with `tokio-cron-scheduler` (or parse `cron` crate) due-task eval → call same `send_chat_message` path headlessly → notify. **Option B (cut):** hide nav/QA claims until engine lands. Do not ship the middle state. |
| **P0-4** | **Agent edits existing artifacts + selection-scoped Ask** | Claude "Edit with Claude"; ChatGPT select→revise | Tools: `doc_patch` (Yjs transaction on `from/to` anchor; diff preview), `slide_update`, `sheet_set_cells`/`sheet_apply_formula`/`sheet_create_chart`, `design_patch`; Studio UX: `DocsStudio` Ask box sends `{artifact_id, anchor_text, selection_range, prompt}`; render diff (green/red) with Accept/Reject before commit; persist `artifact_versions` per accept. Reuse `TipTap Collaboration + Yjs` (deps already present). |
| **P0-5** | **Approvals + hard-stop for browser (and future shell)** | ChatGPT access-vs-action split; Nanobrowser Ask; Claude per-app approval | Rust: `pending_approvals` table + `chat://approval` event; React: non-blocking Allow / Allow-project / Deny card (consequential = submit/send/delete/payment/drive-write); Browser: `aiPaused` must cancel `CancellationToken` in `live_action` loop, not just hide status; add `browser_download(url)` (WebView2 download) + approval-before-click for `type=submit`. |
| **P0-6** | **Cost/token meter + context compaction** | Codex `/status` + `/compact`; Cursor usage | DB: `usage_events` (`provider_id,model_id,tokens_in/out,est_cost,conversation_id`); providers: parse `usage` from Anthropic/OpenAI SSE (fields already partially ignored — capture them); UI: TelemetryBar gains `depth N · ✦ N · ctx %` + per-turn cost; Compaction: when history > budget (use `context_window` from `models` table), summarize oldest turns via same provider, store `compacted_summary` message, skip them in `chat_history`. |
| **P0-7** | **Real voice dictation (cloud Whisper wiring)** | ChatGPT dictation; SPEC M5 | Frontend: `MediaRecorder` + `getUserMedia` in `HomeView`/composer mic (replace empty-audio call), live RMS waveform via `AudioContext` analyser (30 fps), stop→base64→existing `transcribe_audio` (Rust already posts `whisper-1`); fallback: `webkitSpeechRecognition` when cloud key absent (SPE C message already suggests this — implement it). |
| **P0-8** | **Chat export + edit/resend + branch-v1** | LibreChat/Cherry; Claude edit-resend | Export: Markdown/PDF (via `office` + `tauri-plugin-fs` save dialog) from `ChatThread` overflow; Edit-resend: `messages` becomes versioned (`parent_id`, `is_active`); Branch: "Fork from here" duplicates conversation slice. FTS5 search already exists — surface per-conversation Find in `ChatThread`. |
| **P0-9** | **Updater + crash-safe drafts + single-instance** | Tauri table stakes | `tauri-plugin-updater` + `tauri-plugin-single-instance` + `tauri-plugin-notification`; Rust: startup recovery scan (SQLite WAL already on — add `PRAGMA journal_mode=WAL` verification + draft buffer table `drafts`), Settings→About update check. |
| **P0-10** | **Whiteboard agent tool (or remove from 5-studio claim)** | Excalidraw is MIT — agent should drive it | `create_whiteboard` / `board_update` via Excalidraw JSON + Mermaid→Excalidraw conversion (SPEC §5.5); if not now, UI copy must stop implying agent parity. |

*Exit criteria for P0:* (a) user can drop a PDF + CSV + PNG and ask grounded questions; (b) agent can revise paragraph 3 in place with diff; (c) MCP/Memory/Scheduled are either fully usable from Settings or fully hidden; (d) long thread compacts and shows cost; (e) mic actually records and transcribes; (f) settings show updater status. **Nothing else ships until (a)–(c) pass.**

### 5.2 P1 — Differentiators that make Apsis special (6–14 weeks)

| # | P1 differentiator (moat-building) | Apsis-specific edge | Implementation sketch |
|---|---|---|---|
| **P1-1** | **Deep Research mode** (planner → parallel search/browse → cited report) | Local-first + SSRF-safe browser + BYOK models = private research Claude/ChatGPT can't match for companies that can't send docs to OpenAI | Rust: `research` orchestrator (planner LLM → `tokio::spawn` fan-out of `web_search`+`browser_open_and_read` → synthesizer → `create_doc` report with `[n]` markers → citation renderer + bibliography (APA/Chicago/IEEE templates) + PDF/MD download); UI: Research toggle in composer + Sources panel (reuse `browser_highlight`). Add `pdf` fetch+parse via reqwest + `lopdf` for academic PDFs. |
| **P1-2** | **Python sandbox (data analysis + real charts)** | Tauri sidecar keeps footprint small; no cloud sandbox lock-in | Sidecar: bundled `python` via `tauri-plugin-shell` sidecar (uv + PEP 723 pinned deps) OR `Pyodide`-in-WebView for JS; FS allowlist = `attachments/` + `exports/`; net off; timeout 60 s; output → Recharts widgets + cleaned CSV + PDF (reuse office). Tool: `execute_python(code, inputs)`. Security: LobsterAI-style renderer/executor boundary (SPEC reference). |
| **P1-3** | **OAuth connectors (Drive/Notion/Slack/GitHub/Calendar)** | Reuse ChatGPT PKCE loopback (`run_pkce_loopback`) — proven pattern | Per-connector PKCE + `keyring` token store (reuse `secrets/mod.rs` chunking); MCP-remote or REST tools (`drive_search`, `notion_query`, `slack_post`…) surfaced as `ToolDefinition`s behind per-chat toggles (`+ → Connectors` pattern from Claude). Approval-gated writes (P0-5). |
| **P1-4** | **Skills / Plugins directory (Goose-style)** | Only OSS competitor with 5 studios + browser + connectors — bundle as *Workflows* | Skills: Markdown `SKILL.md` (instructions + tool allowlist) in `~/.apsis/skills/`; Plugins: skill+connector+subagent bundle; UI: Sidebar "Skills" section (replaces Proposal in SPEC sidebar now limited to home/projects/artifacts). Subagents: `summon`-style `spawn_subagent(prompt, tools)` with parallel `tokio::join` — reuses existing loop; add per-subagent model + usage attribution (Course-of-Cursor lesson). |
| **P1-5** | **Local LLM + offline manager** | Jan/Msty win on offline, lose on footprint — Apsis can do both | Ollama/LM Studio/vLLM detect (extend `detect_local_providers`); model pull/list/delete via provider APIs; offline banner + queue; local embeddings for P0-2 (via Ollama `/api/embed`); local Whisper (`whisper-rs` + `cpal`/`rubato` per SPEC §2.2 — deps not yet in Cargo) as opt-in download. |
| **P1-6** | **Computer-use opt-in (vision + coordinates)** | Apsis's isolated browser + SSRF posture is *safer* than Claude's approved-app desktop | WebView2 `CapturePreviewImage` → screenshot → model returns `left_click`/coordinate loop (Claude API shape); OS control via `enigo` or Win32 `SendInput`; hard-gated by P0-5 approvals + per-site allowlist + takeover overlay (reuse browser cursor overlay). Ship as *browser-only* first; full-desktop (UI-TARS-style) only if demand proves out. |
| **P1-7** | **Voice mode + image generation (BYOK)** | BYOK mult-modal: user picks their image/voice provider | Voice: reuse P0-7 capture + OpenAI-compatible `/audio/speech` TTS + interruptible playback; Image: `generate_image(prompt)` via OpenAI-compatible `/images/generations` → Design studio layer + chat attachment. |
| **P1-8** | **Prompt library + reusable workflows + Sites-light** | Knowledge workers live in templates; ChatGPT Sites proves sharing value | Templates table + `/`-commands in composer; Workflows: saved tool sequences (Skyvern/Goose-recipe shape); Sites-light: HTML artifact → `export`/local static publish (no cloud hosting v1). |
| **P1-9** | **Sheets/Docs fidelity upgrades** | OfficeCLI sidecar already detected — use it for real | Import `.docx/.xlsx/.pptx` via OfficeCLI `watch`/DOM (Apache-2.0 per blueprint); Sheets: conditional formatting + charts (or Imperative FortuneSheet/Univer swap behind feature flag — keep license check in CI per `cargo deny`); Docs: tracked insertions/deletions (Suggesting mode). |

### 5.3 P2 — Moonshots (only if P0+P1 retention proves out)

| # | Moonshot | What it takes |
|---|---|---|
| **P2-1** | **Multi-device sync + cloud continuation** | E2E-encrypted SQLite + Yjs CRDT sync (Yjs already in bundle); Rust sync engine (`rusync` over WebSocket); at-rest `SQLCipher` (`rusqlite` + `sqlcipher` feature) + key export via OS keyring; Claude-cloud-style "continue when closed" (needs headless runner + tray). |
| **P2-2** | **Team / shared workspaces** | Same sync substrate + access control; audit log becomes first-class (P0 `tool_calls_json` → filterable viewer). |
| **P2-3** | **Full OS computer use (UI-TARS-class)** | Vision-model-tuned grounding, multi-monitor (UI-TARS desktop), AX-tree + screenshot fusion; safety case: VM/container mode (Bytebot lesson) before user-machine mode. |
| **P2-4** | **Local generation stack** | Local image (`candle`/Stable Diffusion), local video/voice synthesis — only if hardware-min story matches Jan/Msty (8 GB floor). |
| **P2-5** | **Marketplace + Sites hosting** | Extension signing, review, hosted Sites + automations (OpenAI Sites shape); requires P2-1 sync first. |

---

## 6. Risks, Moats & What NOT to Build

**Risks if P0 is skipped:**
- **Demo-ware perception** — `.qa` screenshots + SPEC M6 claims vs. disabled button + invisible M6. Screenshots are not retention.
- **Safety liability** — adding folder/shell/computer-use without approvals/sandbox repeats Claude's no-sandbox desktop mistake, but without Anthropic's trust budget. P0-5 is non-negotiable.
- **Footprint creep** — Python sidecar + Whisper weights + local models + synced CRDTs can quietly turn a 16 MB app into a 500 MB one. Budget every P1 download (Whisper 75–142 MB, Python ~30 MB, model GBs) against the Tauri promise; keep them opt-in and lazy.
- **License contamination** — Cherry (AGPL) code must never enter this repo; tldraw (commercial/watermark) already correctly rejected. Keep `cargo deny check licenses` + `license-checker` in CI (OPEN_SOURCE_BLUEPRINT §3). FortuneSheet (MIT) vs. Univer XLSX-bridge (commercial) decision must stay deliberate.
- **Identity ≠ retention** — The Orbital Void brand tests well in screenshots (`.qa/redesign-home.png`, `revamp-home.png`) but every credentialed competitor retains on *files + edits + memory + speed*. Identity work after P0 should be *zero* until the composer accepts a file.

**Moats worth defending:**
1. **Isolated + watchable + SSRF-safe browser** — no hyperscaler or OSS app combines in-app isolation with this safety posture. Extend it (vision, downloads, takeover) rather than replacing it with a cloud browser.
2. **Five surfaces + BYOK + local-first** — Goose has agents without studios; Cherry has chat without studios; Claude/ChatGPT have studios without BYOK/local-first. That intersection is defensible *if* P0 lands.
3. **QA + mock infrastructure** — `ui-qa.mjs`, CDP refs, Mock Studio, `data-testid` discipline. Most OSS apps cannot test UIs at this cost. Keep it; add tests for every P0 item.
4. **Native OOXML export** — minimal today, but a real foundation for OfficeCLI-backed fidelity (P1-9). OpenOffice-grade autonomy is rare in BYOK desktops.

**What NOT to build (explicitly):**
- A sixth studio. Five is already two more than any competitor; depth beats breadth.
- A cloud browser / hosted agent grid. It breaks local-first privacy and footprints; Operator/Claude own that lane.
- Full-desktop automation as the next milestone. Bytebot/UI-TARS prove the cost; browser-only computer use is the right v1 (P1-6).
- Custom GPTs / GPT Store clone. OpenAI is retiring them; Skills + Plugins cover the need without a marketplace.
- Python ML training / RL trajectories (SPEC already defers Hermes MLOps). Out of scope permanently.

---

## 7. Appendix A — Apsis File Inventory (audited)

| Path | Lines (approx) | Role | Gap note |
|---|---|---|---|
| `src/App.tsx` | 279 | Shell, split-pane mount, Ctrl+K/N/B/. shortcuts, lazy studios | No branch/edit/export wiring |
| `src/app/HomeView.tsx` | 700 | Composer, + menu, project assign, voice flag | Attach disabled; voice empty-call; no drag-drop |
| `src/app/Sidebar.tsx` | ~500 | Rail (Home/Projects/Artifacts), search, provider beacon | No Scheduled/Memory/MCP/Plugins nav (SPEC promised) |
| `src/app/CommandPalette.tsx` | ~600 | Ctrl+K grouped palette | Strong; no prompt-library section |
| `src/features/chat/ChatThread.tsx` | 965 | Thread, tool accordions, Copy/Regenerate, Mermaid widgets | No branch/edit/export/find/cost |
| `src/features/openui/WidgetRenderer.tsx` | 818 | Recharts + Mermaid widgets | chart/table only |
| `src/features/browser-pane/BrowserPane.tsx` | 640 | Tabs, URL bar, Pause/Take-control, AI status | `aiPaused` UI-only; single webview |
| `src/features/studios/docs/DocsStudio.tsx` | 966 | TipTap/Yjs, comments, versions, Ask box | Ask discards anchor; fixed-outline backend |
| `src/features/studios/slides/SlidesStudio.tsx` | 643 | Thumbs, overflow check, Present, PPTX export | Human-only editing + agent create |
| `src/features/studios/sheets/SheetsStudio.tsx` + `formulaEngine.ts` | 1,378 + ~600 | Custom grid + 7-fn evaluator | No charts/VLOOKUP/import |
| `src/features/studios/design/DesignStudio.tsx` | 451 | Artboard, zoom, HTML/SVG export | No PNG/PDF; no agent patch |
| `src/features/studios/whiteboard/WhiteboardStudio.tsx` | 879 | Excalidraw embed + theming | No agent tool |
| `src/lib/ipc.ts` / `store.ts` / `types.ts` | 875 / 1,262 / 320 | Typed IPC wrappers (incl. browser mock fallbacks), Zustand store, Rust-mirrored types | Mock fallbacks mask server gaps in non-Tauri dev |
| `src-tauri/src/lib.rs` | 213 | Builder, 60+ command registrations, QA mode, scheduler ticker spawn | Scheduler spawn is storage-only |
| `src-tauri/src/commands/mod.rs` | 1,203 | `send_chat_message` loop, artifacts, comments, versions, `stream_doc_draft`, browser IPC, memory/MCP/scheduled CRUD, `transcribe_audio` | No usage, no attachments, no compaction, no approval |
| `src-tauri/src/commands/agent_tools.rs` | 915 | `SYSTEM_PROMPT`, 11 tools, `web_search`, HTML sanitizer | Create-only; no whiteboard/shell/code/memory/MCP tools |
| `src-tauri/src/browser/mod.rs` | 1,480 | Child webview lifecycle, `LIVE_BROWSER_RUNTIME` JS, SSRF guards, static reader | Public-only; no screenshots/downloads; 6k-char caps |
| `src-tauri/src/office/mod.rs` | 989 | OOXML builders, `officecli` detect, export dispatch | Minimal fidelity; no import/PDF |
| `src-tauri/src/providers/*` | anthropic 593 / chatgpt_oauth 786 / openai_compat 1,053 / mock 319 / mod 321 | Unified trait, PKCE, curated catalogs | No image/vision/embedding/audio-vision blocks |
| `src-tauri/src/storage/mod.rs` | 1,543 | WAL SQLite + FTS5, 13 tables, migrations v1–v4 | No attachments/knowledge/usage/approvals drafts |
| `src-tauri/src/mcp/mod.rs` | 139 | PATH probe only | `rmcp` absent by design comment |
| `src-tauri/src/scheduler/mod.rs` | 86 | 60 s log ticker + `run_task_now` | No cron eval, no headless execution |
| `src-tauri/src/secrets/mod.rs` | 220 | OS keyring + chunking + QA memory | Strong; no at-rest DB encryption |
| `Cargo.toml` | — | Tauri 2, tokio, rusqlite, keyring, reqwest, zip, base64, url | No `cpal`/`rubato`/`whisper-rs`/`rmcp`/`sqlite-vec`/`pdf`/`image`/`updater`/`single-instance` |
| `package.json` | — | React 19, TipTap/Yjs, Excalidraw, Mermaid, Recharts, KaTeX | No shiki, no `tauri-plugin-dialog/fs/shell/updater` |
| `dist/` | 16 MB | Bundled frontend | Excalidraw 6.4 MB + Mermaid 5.1 MB dominate (lazy) |

---

## 8. Appendix B — License Traps to Keep Avoiding

| Source | License | Rule for Apsis |
|---|---|---|
| Cherry Studio | **AGPL-3.0** | Clean-room inspiration only (provider UX, model toggles). **Zero code copying.** Already correctly noted in blueprint — keep it. |
| tldraw | Commercial/watermark | Already rejected; Excalidraw (MIT) is the correct whiteboard. |
| OpenWork `/ee` | Proprietary EE | Never touch; MIT core patterns only (MCP hub shape). |
| Univer XLSX import/export bridge | Commercial | Pair Univer Core (Apache-2.0) with OfficeCLI (Apache-2.0) or stay on FortuneSheet (MIT). |
| Everything Apsis borrows (OpenUI, OfficeCLI, GenOffice, Hermes patterns, Eigent/AionUi/LobsterAI shapes, TipTap/ProseMirror/Yjs, Excalidraw, Recharts, `rmcp`, `whisper-rs`, `cpal`/`rubato`) | MIT / Apache-2.0 / Unlicense | Permitted with attribution in `THIRD_PARTY_NOTICES.md` + CI `cargo deny` gate. Maintain both on every dependency change. |

---

## 9. Appendix C — Verification & Methodology

**Apsis audit method:** (1) `find`/`grep`/`cat` over `src/` + `src-tauri/src/` + docs; (2) line counts via `wc`; (3) targeted probes for each mission area (attach/drag/folder, image/vision/voice/TTS, sandbox/python, subagent/parallel, compaction, approvals, costs, branching, export, updater/audit/encryption). Key negative results were confirmed by *absence* of mutually exclusive code (e.g. no `MediaRecorder`, no `rmcp`, no `attach_file`, no `execute_code`, no `branch`/`fork` IPC) rather than by a single grep miss.

**Competitor research method:** live `codex_search` (high context) over official sources: Anthropic help center + platform docs + Cowork guide, OpenAI help center + index posts + cloud-browser docs, vendor GitHub READMEs/docs (Cherry, Open WebUI, AnythingLLM, LibreChat, Goose, Jan, Msty, OpenHands, Browser-Use, Skyvern, Stagehand, Bytebot, OpenManus, Kortix/CompanyOS, UI-TARS, DeerFlow, SurfSense, Nanobrowser). Where sources disagreed or were silent (Deep Research parallelism, Slides/Design version history, custom-GPT retirement date), the report flags the uncertainty instead of filling it.

**Known limits:** (1) Competitor UIs change weekly; file caps, dates, and "retired vs. renamed" statuses should be re-checked quarterly. (2) Apsis cold-start/RAM/installer numbers are *targets from SPEC* + `dist/` size, not measured runtime telemetry — measure before marketing them. (3) ChatGPT "Work" and "Canvas retired" items reflect Nov-2026 search snapshots and may have been re-branded again; treat them as directional, not contractual.

---

*End of report. File: `C:\DEV\Kotoba-\COMPETITIVE_GAP_ANALYSIS.md`.*
