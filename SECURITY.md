# Kotoba Security Policy

This policy describes Kotoba's current security controls and their limitations. Earlier proposals are retained in the [project archive](docs/history/).

> Kotoba is a local-first desktop application. Using it does not by itself make any deployment HIPAA-, CMMC-, SOC 2-, or ISO 27001-compliant; those frameworks also require organizational controls that remain the deployer's responsibility.

## Supported versions

| Version | Supported |
|---|---|
| Latest stable release on [GitHub Releases](https://github.com/killianmiles27/Kotoba/releases) (currently the v1.0.x line) | Yes — security fixes are released here |
| Older releases | No — please update to the latest release |

There is no separate long-term-support branch. Fixes are not backported to older releases unless explicitly announced in the [changelog](CHANGELOG.md).

## Reporting a vulnerability

Please report suspected vulnerabilities **privately** — do not open a public issue:

- Go to the repository's **Security** tab → **Report a vulnerability** (GitHub private vulnerability reporting): <https://github.com/killianmiles27/Kotoba/security/advisories/new>

Please include:

- Affected version and platform (Windows / macOS / Linux)
- Affected component (local AI, a provider, a studio, the updater, MCP, sandbox, …)
- Impact, reproduction steps or a proof of concept, and relevant logs with secrets redacted
- Your deployment profile if you use one (`standard`, `enterprise`, `healthcare_hipaa`, or `defense_airgap`)

**Never** submit real API keys, credentials, personal data, or confidential documents in a report.

Response targets: acknowledgment within 3 business days, triage within 10 business days, and a fix or documented mitigation within 30 days for high/critical issues where technically feasible. We ask for coordinated disclosure — at least 90 days, or a mutually agreed window, before public disclosure. Good-faith research within these bounds is welcome; please do not run denial-of-service tests, access other users' data, or test systems you don't own.

## How Kotoba handles your data today

### Storage — plaintext SQLite, keys in the OS keyring

- Chats, projects, memories, and documents are stored in a local **SQLite database** opened with the bundled `rusqlite` driver. The shipped build does **not** encrypt the whole database at rest (there is no SQLCipher in the current build), and the AES-256-GCM "matter cipher" module in the codebase is not wired into the main database path. Anyone (or any process) with access to your OS account, backups, or disk can read the database file — protect the machine and your backups accordingly.
- API keys and provider secrets are stored in your **OS keyring** (Windows Credential Manager, macOS Keychain, or Linux Secret Service) via the `keyring` crate, never in the database. Decrypted secrets are cached in memory for the lifetime of the process.
- The built-in local AI engine listens on **loopback only** (127.0.0.1) and sleeps after five idle minutes, releasing GPU memory.

### Network — egress depends on the profile and features you use

Kotoba makes outbound connections when you use them:

- **Cloud providers** (including ChatGPT, Anthropic, OpenRouter, Mistral, and OpenAI-compatible APIs) receive the credentials needed to authenticate requests, along with prompts and context you send to them.
- **Web research and the Live Browser:** search engines, fetched pages, and sites you open in the in-app browser.
- **MCP servers** you configure, and **model/runtime downloads** when you install Built-in Local AI (artifacts are pinned by exact size and SHA-256 and verified before use).
- **Update checks:** the app queries GitHub Releases for the latest version and downloads updates from there.

Kotoba applies deployment profiles to its own provider and network clients. The `standard` profile permits normal network use, `enterprise` and `healthcare_hipaa` apply endpoint allowlists, and `defense_airgap` limits the app's network access to loopback. Managed deployments also need a host firewall for subprocesses and other software running under the same OS account.

The harness and CLI use data-loss prevention checks on selected operations. Review documents and prompts before sending them to a cloud provider because coverage varies by operation.

### Processes — local code execution and MCP servers

- **Code execution tool** (Python/JavaScript): runs locally with your OS user privileges. The environment is scrubbed (secret-like variables removed), execution has a timeout and output caps, and resource limits apply (Windows Job Object / Unix `rlimit`s). However, this is **not an OS sandbox**: by default the code tool is allowed network access, "network denied" mode works by pointing proxy environment variables at a dead loopback port rather than by firewall rules, and there is no filesystem boundary beyond working-directory scoping. Only run code you trust.
- **MCP servers** are local processes you configure; they run with your privileges and your configured environment. Treat an MCP server like any other program you install — review it before enabling it. (A pinning broker for harness-mode MCP exists in the codebase; the interactive agent path does not enforce it for every server.)
- The model is treated as an untrusted planner: it can propose tool calls, but file writes, code execution, exports, and deletes go through the app's approval/policy gates. Approval prompts are a safety net, not a guarantee — read them before approving.

### Update verification

Starting with v1.0.2, official builds verify an Ed25519 publisher signature for the stable release version, installer name, and SHA-256 digest. Kotoba checks the downloaded bytes before launching the installer. If verification is unavailable, the app offers the [GitHub Releases page](https://github.com/killianmiles27/Kotoba/releases) for a manual download. Users upgrading from v1.0.1 or earlier can install v1.0.2 manually to start using signed updates.

### Things Kotoba does not do

- No telemetry or analytics SDKs are bundled.
- Audit records and logs contain hashes, key names, and decisions — not secret values or prompt bodies. (Logs are local; review them before sharing.)
- Kotoba cannot protect data once you send it to a third-party provider, paste it into a web page, or export it — those destinations' policies apply.

## Practical hardening checklist

- Keep Kotoba and your OS current; install updates from the Releases page or the in-app updater promptly.
- Use OS disk encryption / account protections for the machine holding the SQLite database and backups.
- Prefer Built-in Local AI or Ollama for sensitive material; review each cloud provider's data policy before sending confidential content.
- Enable a restrictive deployment profile (`enterprise`, `healthcare_hipaa`, or `defense_airgap`) on managed/regulated machines, and back it with host firewall policy.
- Run only trusted code through the code-execution tool, and only review-verified MCP servers.
- Never paste API keys into chats, documents, or web pages — enter them in Settings so they land in the OS keyring.

## License

Kotoba is licensed under **AGPL-3.0-only** (see [`LICENSE`](LICENSE), `package.json`, and `src-tauri/Cargo.toml`). Earlier planning documents discussed possible future relicensing; nothing in those documents changes the current license. Third-party attributions are in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
