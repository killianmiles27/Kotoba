# Changelog

All notable changes to Kotoba are recorded here, following [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Download installers for your platform from [GitHub Releases](https://github.com/killianmiles27/Kotoba/releases).

## [Unreleased]

No unreleased changes recorded yet.

## [1.1.0] — 2026-12-19

- **Chat safety:** Atomic draft/selection/project/mode preservation on first attachment, fair multi-source attachment budgeting with passage retrieval and coverage metadata, pre-read image validation with local resize and vision-unsupported notices, per-file mixed-batch feedback with PDF limit explanations and retry, non-destructive regeneration snapshots with version switching and Undo, and queued follow-ups during streaming (**Send next**, **Edit**, **Cancel**, **Stop and send**).
- **Quick assistant & simplified Home:** Quick assistant config, reserved-shortcut collision checks, multi-monitor/DPI-safe placement clamping, explicit capture-and-return panel, workspace handoff, and streamlined Home intent chips with unfinished-work priority.
- **Resume, search & memory:** Safe resume state restoration, paginated and project-filtered local passage search with highlighted jump, scoped relevance-scored memory retrieval beyond 20 entries, temporary-chat local exclusion and cleanup, and improved project knowledge scoring with citations and project isolation.
- **Documents & exports:** One-click handoff to Docs/Sheets/Slides with source-turn backlinks, targeted text revision diff/hunks/undo, clean formatted and plain-text copy, durable Design save-state flushing, Office/PDF round-trip disclosures, and conflict-safe atomic exports with outside-edit detection.
- **Research, media, workflows & sync foundations:** Pure tested engines for verifiable research citations, private-tab-safe browser evidence, OCR deduplication, read-aloud state machine, meeting note retention gating, image provider disclosures, reusable workflows with overwrite safety, DST-safe schedules with redacted notifications, opt-in encrypted Kotoba sync conflict preservation, and mobile capture inbox queuing.
- **Docs & polish:** Updated README, SECURITY, THIRD_PARTY_NOTICES, and developer guide; archived internal planning notes under `.local-docs/`.

## [1.0.2] — 2026-12-11

- Added publisher signature and SHA-256 verification before Kotoba launches an update installer.
- Improved keyboard navigation, focus visibility, and deletion confirmations in Settings and Studios.
- Moved the Whiteboard engine out of the startup bundle and updated ZIP, SQLite, and YAML dependencies.
- Clarified provider authentication, local storage, and hardware requirements in onboarding and the documentation.

## [1.0.1] — 2026-12-10

- Dark mode overhaul, offline fonts, local vision fallback, model-aware auto-compaction, per-chat studio scoping, browser cleanup, context ring, and UI speedups.

## [1.0.0] — 2026-12-09

- Introduced the tabbed workspace, improved interface performance, fixed a PolyStrata issue in Local AI, and reviewed security controls.

## [0.1.8] — 2026-12-09

- Upgraded Local AI to PolyStrata with Qwen 4, multi-token prediction and vision support. Fixed issues found during testing.

## [0.1.7] — 2026-12-08

- Updated the managed Strata runtime and dependencies, fixed external links and title bar behavior, and moved CI to Node 24.

## [0.1.6] — 2026-12-08

- Overhauled live browser extraction, visual inspection, controls, and pacing.

## [0.1.5] — 2026-12-08

- Added the all-day color scheme and Qwen 4 on Strata v0.2.29 for RTX cards with at least 8 GB of memory.
- Revised writing instructions to reduce generic responses, improved everyday chat controls, and fixed release packaging on all platforms.

## [0.1.4] — 2026-11-30

- Docs writing guidance and Inkling High.

## [0.1.3] — 2026-11-29

- Clean Windows uninstall, in-app Remove Local AI, and CI publish fixes.

## [0.1.2] — 2026-11-29

- Silent in-place updates, live agent activity status, and AGPL-3.0 license.

## [0.1.1] — 2026-11-29

- Fixed Local AI turn completion, tuned generation speed, and added a safeguard for concurrent chats.

## [0.1.0] — 2026-11-29

- Kotoba v0.1.0 — local-first desktop AI workspace with Built-in Local AI.

[Unreleased]: https://github.com/killianmiles27/Kotoba/compare/v1.0.2...HEAD
[1.0.2]: https://github.com/killianmiles27/Kotoba/releases/tag/v1.0.2
[1.0.1]: https://github.com/killianmiles27/Kotoba/releases/tag/v1.0.1
[1.0.0]: https://github.com/killianmiles27/Kotoba/releases/tag/v1.0.0
[0.1.8]: https://github.com/killianmiles27/Kotoba/releases/tag/v0.1.8
[0.1.7]: https://github.com/killianmiles27/Kotoba/releases/tag/v0.1.7
[0.1.6]: https://github.com/killianmiles27/Kotoba/releases/tag/v0.1.6
[0.1.5]: https://github.com/killianmiles27/Kotoba/releases/tag/v0.1.5
[0.1.4]: https://github.com/killianmiles27/Kotoba/releases/tag/v0.1.4
[0.1.3]: https://github.com/killianmiles27/Kotoba/releases/tag/v0.1.3
[0.1.2]: https://github.com/killianmiles27/Kotoba/releases/tag/v0.1.2
[0.1.1]: https://github.com/killianmiles27/Kotoba/releases/tag/v0.1.1
[0.1.0]: https://github.com/killianmiles27/Kotoba/releases/tag/v0.1.0
