# Kotoba developer guide

See [Contributing](../CONTRIBUTING.md) for prerequisites, setup and the full CI checklist. From the repository root, use `npm run tauri dev` for the desktop app or `npm run dev` for the frontend preview. Both use port 1420 by default. Run one at a time.

## Where to make changes

| Area | Source |
|---|---|
| App shell, navigation and composer | [src/App.tsx](../src/App.tsx) and [src/app/](../src/app/) |
| Chat, settings, projects, browser and editors | [src/features/](../src/features/) |
| Shared controls and appearance | [src/components/](../src/components/), [src/theme/](../src/theme/) and [src/index.css](../src/index.css) |
| State and desktop API calls | [src/lib/store.ts](../src/lib/store.ts) and [src/lib/ipc/](../src/lib/ipc/) |
| Native commands, storage, providers and exports | [src-tauri/src/](../src-tauri/src/) |
| Desktop permissions | [src-tauri/capabilities/](../src-tauri/capabilities/) |
| Build, test and release scripts | [scripts/](../scripts/) and [GitHub workflows](../.github/workflows/) |

## Test the interface in a browser

Run `npm ci` once and install Edge or Chrome. These scripts start their own server and launch a browser through Playwright. The preview uses simulated desktop APIs. Check native file handling, permissions and persistence in the desktop app as well.

| Check | Command | Report |
|---|---|---|
| Studio interactions | `node scripts/perf-studio-flows.mjs --qa-only` | `.qa/studio-flows.json` |
| Navigation, settings and search | `node scripts/perf-feature-flows.mjs` | `.qa/feature-flows-latest.json` |
| Startup and interaction timings | `node scripts/perf-bench.mjs --preview` | `.qa/perf-latest-preview.json` |

## Inspect the Windows desktop app

Use a dedicated PowerShell session and test data. These settings enable a local WebView2 debugging endpoint for the session.

```powershell
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9222"
$env:APP_QA_MODE = "1"
npm run tauri dev
```

With the app running, open a second terminal at the repository root.

```sh
npm run qa:snapshot
node scripts/ui-qa.mjs audit --viewports 1024x700,1440x900,1920x1080
node scripts/ui-qa.mjs screenshot --out .qa/home.png --max-width 1280
```

The snapshot lists interactive elements and writes their references to `.qa/last-refs.json`. Refresh the snapshot after navigation. The audit checks layout, contrast, target sizes and labels. It exits with code 1 when it finds issues.

Run `node scripts/ui-qa.mjs --help` for interaction commands and endpoint options. Close the app and the dedicated PowerShell session when finished. Git ignores reports and screenshots under `.qa/` and `qa/`.
