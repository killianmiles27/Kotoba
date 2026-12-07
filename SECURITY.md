# Kotoba Security & Compliance Guide

**Applies to:** Kotoba v2 enterprise work-harness target (`v0.1.4` baseline).
**Status:** Architecture and control documentation. Controls described here are
enforced by the milestone test gates, not by prose. See
`KOTOBA_WORK_HARNESS_OVERHAUL_SPEC.md` §§4.4, 5, 6 (M1, M2, M6).

## 1. Honesty & Compliance Notice

> Software architecture *enables* compliant deployments but does not by itself constitute HIPAA compliance, CMMC certification, SOC 2 assurance, or ISO 27001 certification. Organizational governance, BAAs, risk assessments, physical security, and independent audits remain the deployer's responsibility.

This notice must also appear in the application UI wherever a Deployment
Profile is selected or displayed. A profile badge is a configuration state,
not a certification badge.

## 2. Security Model and Trust Boundaries

Kotoba is a local-first desktop application with a native Rust harness. The
central design rule is: **the model proposes; the harness decides.** Large
language models — including fine-tuned local models — are treated as
*untrusted planners*. They never execute tool calls, network requests, file
writes, exports, or plugin installs directly.

```text
User / Admin (trusted principal, authenticated by the OS)
        |
        v
Tauri UI / kotoba-cli  --->  Kernel state machine (trusted computing base)
                                   |
                     +-------------+-------------+
                     v                           v
             Deterministic Policy          Audit Ledger
             Engine (fail-closed)          (SHA-256 chain,
                     |                     Ed25519 checkpoints)
                     v
             OS Sandbox / Capability Broker
                     |
        +------------+------------+---------------+
        v            v           v               v
   Local files   Evidence store  Local model   MCP/skills
   (matter)      (claims/hashes) (loopback)    (signed only)
```

### 2.1 Trust matrix

| Component | Trust level | Allowed | Explicitly not allowed |
|---|---|---|---|
| Human operator / administrator | Trusted principal | Select signed admin policy, approve hash-bound actions, export WORM audit bundles | Bypass approval gates while a higher-classification matter is active |
| Kernel state machine (`kernel/`) | Trusted computing base | Enforce stage transitions, budgets, idempotency, staged revisions | Accept model-supplied authority or skip Verify/ReviewCommit |
| Policy engine (`policy/`) | Trusted, deterministic (no LLM) | Allow/deny/require-approval decisions, DLP scans, egress classification | Interpret natural-language instructions as policy |
| Model (`local_ai/`, BYOK providers) | **Untrusted planner** | Emit structured plans, drafts, citations, tool *proposals* | Open sockets, mutate originals, approve its own output, install plugins |
| Tools / MCP servers / skills | Untrusted capability bearers | Run only pinned, signed, capability-scoped operations | Change schema or binary without re-approval; egress when profile forbids it |
| Audit ledger (`audit/`) | Trust anchor for evidence | Record hashes, decisions, outcomes; sign checkpoints | Log raw prompts, document bodies, PII/PHI, or credentials |
| Evidence store (`evidence/`) | Matter-scoped trust boundary | Content-addressed immutable sources and anchored claims | Serve a source from another matter or a higher classification |
| OS / storage / network | External boundary | OS keychain, encrypted matter temp dirs, host firewall | Assumed trusted by Kotoba; deployer must physically and administratively protect it |

### 2.2 Model-as-Untrusted-Planner controls

1. **Structured output only.** Model output is parsed as a typed plan;
   free-form text cannot become a capability.
2. **Deterministic gate before execution.** Every read, write, exec, model
   call, export, network request, plugin install, and delete crosses
   `HookPoint` evaluation in `policy/`. Confidential / PHI / CUI or a failed
   DLP check fails closed.
3. **Hash-bound approvals.** Approvals bind `action + target_path +
   diff_sha256` and expire. Any artifact change invalidates the approval.
4. **Isolation.** Worker processes run under OS sandboxes (Windows Restricted
   Token + AppContainer + Job Object; Linux namespaces + seccomp; equivalent
   macOS hardening) with matter-scoped, securely wiped temp directories.
5. **Verification before commit.** `evidence/verifier.rs` checks source
   membership, quote anchors, numeric tie-outs and cross-matter leakage;
   unsupported claims are surfaced before human review.
6. **Tamper-evident history.** SHA-256 hash-chained audit events and periodic
   Ed25519 checkpoints can be verified offline with
   `kotoba-cli audit verify --db <path>`.

Threats explicitly in scope: prompt injection in Office/PDF content, symlink
and path traversal, archive bombs, macro/external-link smuggling,
cross-matter retrieval leakage, false citation injection, unsigned skill or
MCP schema drift, audit-sink failure, and egress attempts from any phase.

## 3. Deployment Profiles

Profiles are selected from a signed admin policy file (`kotoba-policy.json`)
or onboarding. An invalid, unsigned, or unreadable policy must fail closed to
the least-privileged profile available for that deployment.

| Profile | Network Egress | Local AI / Models | Encryption & DLP | Audit & Approvals | Target Use Case |
|---|---|---|---|---|---|
| **`standard`** | Allowed (BYOK + web search) | Optional Strata / Ollama | OS Keychain secrets; optional DLP warnings | Local audit log; standard write approvals | Individual & SMB office work |
| **`enterprise`** | Allowlisted endpoints only; telemetry off | Local or approved enterprise gateway | SQLCipher encrypted DB; DLP warning/block on egress | Hash-chained audit log; SIEM export; signed skills/MCP | Finance, legal, consulting, EU GDPR |
| **`healthcare_hipaa`** | Deny-by-default (or BAA-allowlisted only); zero telemetry | Local-only preferred | Mandatory SQLCipher + matter isolation; PHI DLP gate before any egress/log/export | Mandatory signed hash-chained audit; human sign-off on clinical/admin outputs; retention/legal-hold | Hospitals, clinics, pharma admin |
| **`defense_airgap`** | **Hard Zero-Egress** (all cloud providers, web tools, updater, DNS, remote fonts disabled at transport layer) | **Local-Only** (verified offline Strata/GGUF bundle + local tokenizer/embeddings) | Mandatory encryption; CUI classification tags; zero external temp leaks | Mandatory signed hash-chained audit + WORM export; two-person/explicit review gates; offline signed skill/plugin bundles only | Defense contractors, CUI (NIST SP 800-171), air-gapped networks |

`defense_airgap` is syntactic-loopback-only: a DNS name that *resolves* to
`127.0.0.1` is still rejected because no resolver is consulted. Updater,
telemetry, remote fonts, cloud providers, and web tools are disabled at the
transport layer, not merely hidden in the UI.

## 4. Air-Gap Assurance

Automated evidence is produced by:

```bash
node scripts/verify-airgap.mjs
```

The script:

1. builds `kotoba-cli` with `cargo build --offline`;
2. runs a sample task with `--profile defense_airgap` against a local loopback
   model stub;
3. attempts an external URL egress (`https://egress.invalid/airgap-probe`) and
   requires an explicit policy denial;
4. exercises an error path and a SIGINT/SIGTERM shutdown;
5. routes non-loopback HTTP(S) through a 127.0.0.1 proxy sink and samples
   process-level TCP/UDP/DNS state (`netstat`, `/proc/net`, or `lsof`);
6. checks CLI exit codes and parsed `trace.jsonl` evidence;
7. writes `qa/airgap-verify.json`.

PASS requires **all** gates to pass and `outbound_packets: 0`. Any proxy
intercept, non-loopback socket, missing denial evidence, unclear shutdown, or
invalid trace produces FAIL with exit code 1. Complement this with a host
firewall default-deny rule and an OS packet capture (`pktmon`/`tcpdump`) for
accreditation-grade evidence; sampled process tables are engineering evidence,
not a certification artifact.

## 5. Compliance Responsibility Matrix

| Framework | Controls Kotoba enables | Deployer responsibilities | Evidence the deployer retains | Kotoba does **not** claim |
|---|---|---|---|---|
| **HIPAA** (45 CFR Parts 160/164) | Local-only or BAA-allowlisted egress, SQLCipher matter encryption, PHI DLP gate, signed hash-chained audit, matter isolation, retention/legal hold | Determine BA/BAA status, risk analysis, workforce training, access and physical safeguards, breach notification, clinical sign-off workflow | Risk analysis, BAA register, access reviews, training records, audit exports, incident tickets | HIPAA compliance or "HIPAA-certified" status |
| **NIST SP 800-171 / CMMC** | `defense_airgap` hard zero-egress, CUI classification tags, offline signed bundles, audit chain + WORM export, two-person review gates | SSP and boundary definition, POA&M, configuration management, personnel screening, media protection, assessor engagement, facility security | SSP, POA&M, air-gap verification JSON, WORM audit bundles, training/screening records | CMMC certification or an assessment result |
| **SOC 2** (AICPA TSC) | Deterministic access/change enforcement, approvals, encryption, immutable logging, exportable audit evidence | Define control design and operating effectiveness, vendor management, change/incident processes, period-of-time monitoring, independent auditor | Change tickets, access reviews, incident records, log retention evidence, management assertions | SOC 2 Type I/II report or auditor assurance |
| **ISO 27001** | Technical controls supporting Annex A topics: access control, cryptography, logging, secure development, supplier/tool governance | ISMS scope, risk treatment plan, Statement of Applicability, management review, internal audit, certification body | Risk register, SoA, internal audit results, management review minutes | ISO/IEC 27001 certificate |
| **GDPR** | Local-first processing, minimization, DLP, retention/legal hold, per-matter isolation, egress allowlists | Lawful basis, Articles 28/30 records, DPIAs, DSAR handling, international-transfer safeguards, breach notification, processor agreements | RoPA, DPIA, DPA/processor register, DSAR log, transfer impact assessments | GDPR compliance certification or lawful-basis determination |

## 6. Cryptographic Primitives Inventory

| Primitive | Crate / source | Used for | Implementation requirements |
|---|---|---|---|
| **SHA-256** | `sha2` | Source and artifact hashes, approval `diff_sha256`, audit `prev_hash` → `event_hash` chain, trajectory/export digests, offline bundle checksums | Canonical byte serialization before hashing; compare digests in constant time where they gate authorization |
| **Ed25519** | `ed25519-dalek` | Signed audit checkpoints, signed skill manifests and built-in skill pack, signed admin policy / offline plugin bundles | Verify offline trust root before use; never accept model-supplied public keys; store private keys in OS keychain or offline HSM |
| **AES-256-GCM** | `aes-gcm` | Matter-scoped workspace/database encryption and file encryption | Unique 96-bit nonce per key; authenticated decryption; key wrapping via OS keychain; rotate/revoke through retention policy |
| **TLS 1.2+** (transport, not a primitive substitution) | `reqwest` with `rustls-tls` | Allowed endpoints in `enterprise` / `healthcare_hipaa` only | Certificate verification always on; disabled entirely at the transport layer in `defense_airgap` |

Kotoba does not implement custom cryptography. Credentials and keys are never
written to audit records, traces, or matter temp directories in plaintext.
Audit records contain hashes, classifications, decisions and outcomes — not
raw prompts, document bodies, or PII/PHI.

## 6.1 Implementation Scope & Hardening Notes

The profile table and compliance matrix describe target controls. This section
records what the current v2 build actually wires up so no profile badge is
mistaken for an already-enabled control.

- **At-rest encryption (shipped path):** `storage/encryption.rs` encrypts
  matter payloads and workspace artifacts with AES-256-GCM, using a per-matter
  HKDF-SHA256-derived 256-bit key, a fresh random 96-bit nonce per payload,
  and authenticated decryption. Master keys are expected to come from the OS
  keychain. The default `kotoba.db` uses bundled `rusqlite` and is **not**
  transparently SQLCipher-encrypted. SQLCipher is an **optional compile path**
  for whole-database encryption: build against a SQLCipher-linked `rusqlite`
  (`libsqlcipher`), keep the DB key in the keychain, and verify the encrypted
  header before relying on the SQLCipher wording in the profile table.
- **Process isolation (shipped primitives):** on Windows, `sandbox/windows.rs`
  provides a RestrictedToken helper (privileges disabled) and creates a Job
  Object with kill-on-close, active-process, memory, CPU and job-time limits;
  policy-denied network is redirected to a loopback sink. On Unix,
  `sandbox/unix.rs` uses a dedicated process group plus `setrlimit` CPU and
  memory rlimits. The RestrictedToken is a helper rather than an automatically
  attached token in the default spawn path, and the job security-limit call is
  best-effort; neither should be treated as AppContainer enforcement.
- **Additional deployment hardening:** AppContainer (Windows) and seccomp-bpf
  with user/mount/network namespaces (Linux) are target layers, not enabled by
  this build. For regulated deployments, launch workers under an
  AppContainer/low-integrity token plus a host firewall default-deny rule, or
  a seccomp-bpf profile with `CLONE_NEWNET` and read-only mounts; on macOS use
  the built-in sandbox profile. Validate the effective restrictions in the
  deployed image instead of relying on the profile label.

## 7. Vulnerability Disclosure

- **Private reporting:** use the repository's GitHub **Security** tab →
  **Report a vulnerability** (private vulnerability reporting). If that
  channel is disabled, contact the repository maintainers through their
  published private security contact. **Do not open a public issue** for an
  unpatched vulnerability.
- **Include:** affected version/commit, deployment profile, affected component,
  impact, reproduction steps or PoC, and relevant redacted logs. Never submit
  real PHI, CUI, credentials, or client documents in a report.
- **Response targets:** acknowledge within 3 business days; triage within 10
  business days; provide a fix or documented mitigation within 30 days for
  High/Critical issues where technically feasible. Complexity and coordinated
  vendor disclosure may extend this with notice.
- **Coordinated disclosure:** allow at least 90 days (or a mutually agreed
  window) before public disclosure. Researchers acting in good faith will not
  be pursued for accidental, minimal-scope testing; do not run denial of
  service, exfiltrate data, or test systems you do not own or are not
  authorized to test.
- **Safe Harbor boundaries:** respect other users' data and production
  systems; stop testing once sufficient evidence to reproduce is obtained.

## 8. Operational Hardening Checklist

- Deploy `defense_airgap` on a physically or logically isolated network with a
  host firewall default-deny rule; remove updater credentials and remote font
  references from the image.
- Verify offline model bundles by SHA-256 and check `host_offloaded_experts ==
  0` plus the reported context window at startup.
- Import only signed skill/MCP bundles; pin binary and tool-schema hashes.
- Keep matter temp directories encrypted and inside the workspace; confirm
  secure wipe on session close.
- Export hash-chained audit logs to WORM storage and verify them with
  `kotoba-cli audit verify --db <path>` on a schedule.
- Retain `qa/airgap-verify.json` per release and re-run it after any change to
  providers, sandbox, updater, or CLI.
- Apply OS patches and manage physical access, accounts, and removable media
  outside Kotoba.

## 9. License Strategy Note

Kotoba `v0.1.4` is licensed `AGPL-3.0-only`. Strong copyleft protects the
commons but can trigger legal review or block distribution in hospital,
enterprise, and defense procurement. The recorded **v2 decision** is to
relicense the Kotoba codebase to **Apache-2.0** to maximize enterprise and
defense adoption, while keeping all bundled third-party dependencies
permissive (MIT / Apache-2.0 / ISC / BSD).

The decision is not self-executing: until the copyright holders approve and
`LICENSE`, `package.json`, and `src-tauri/Cargo.toml` are updated, the
repository legally remains `AGPL-3.0-only`. No AGPL/GPL or commercial-only
third-party code is bundled; see `THIRD_PARTY_NOTICES.md` for the dependency
ledger and the explicitly excluded projects.
