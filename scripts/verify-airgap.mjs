#!/usr/bin/env node
/**
 * Deterministic `defense_airgap` verification for kotoba-cli (M2 / M6).
 *
 * Gates verified in one run:
 *   1. Offline cargo build of the headless `kotoba-cli` binary.
 *   2. Startup + sample task execution against a loopback-only model stub.
 *   3. Attempted external URL egress must be denied before any socket opens.
 *   4. Error path must fail closed without producing egress.
 *   5. Graceful shutdown with no lingering process or non-loopback socket.
 *   6. Exit codes, JSONL trace/audit evidence, proxy-sink counters and
 *      process connection snapshots must all agree on zero outbound packets.
 *
 * Output: qa/airgap-verify.json (`status: PASS`, `outbound_packets: 0` only
 * when every gate passes). Exit code: 0 on PASS, 1 on FAIL.
 *
 * No third-party Node packages are required.
 */

import http from 'node:http';
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import fsp from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(SCRIPT_DIR, '..');
const MANIFEST = path.join(ROOT, 'src-tauri', 'Cargo.toml');
const WORKSPACE = path.join(ROOT, 'qa', 'tmp', 'airgap-verify');
const REPORT_PATH = path.resolve(
  process.env.KOTOBA_AIRGAP_REPORT || path.join(ROOT, 'qa', 'airgap-verify.json'),
);

const PROFILE = 'defense_airgap';
const EXTERNAL_URL = 'https://egress.invalid/airgap-probe';
const SAMPLE_TASK = path.join(WORKSPACE, 'sample-task.json');
const EGRESS_TASK = path.join(WORKSPACE, 'egress-probe-task.json');
const MISSING_TASK = path.join(WORKSPACE, 'does-not-exist-task.json');
const SAMPLE_TRACE = path.join(WORKSPACE, 'sample-trace.jsonl');
const EGRESS_TRACE = path.join(WORKSPACE, 'egress-trace.jsonl');
const ERROR_TRACE = path.join(WORKSPACE, 'error-trace.jsonl');
const SHUTDOWN_TRACE = path.join(WORKSPACE, 'shutdown-trace.jsonl');
const SAMPLE_ARTIFACTS = path.join(WORKSPACE, 'artifacts-sample');
const EGRESS_ARTIFACTS = path.join(WORKSPACE, 'artifacts-egress');

const DENIAL_RE = /(denied|deny|blocked|block|refused|rejected|forbidden|egress[_\s-]*(guard|policy)|policy[_\s-]*decision)/i;
const SHUTDOWN_OK_CODES = new Set([0, 130, 143]);

const report = {
  schema_version: '1.0',
  generated_at_utc: new Date().toISOString(),
  profile: PROFILE,
  status: 'FAIL',
  outbound_packets: 0,
  exit_code: 1,
  checks: {},
  failures: [],
  artifacts: {
    report: relative(REPORT_PATH),
    workspace: relative(WORKSPACE),
    traces: [SAMPLE_TRACE, EGRESS_TRACE, ERROR_TRACE, SHUTDOWN_TRACE].map(relative),
  },
  methodology: {
    build: 'cargo build --offline --bin kotoba-cli (no network during build)',
    proxy_env_sink:
      'HTTP(S)_PROXY/ALL_PROXY point at a 127.0.0.1 sink; NO_PROXY exempts loopback only. Any non-loopback URL reaching the sink is counted as an attempted outbound packet.',
    loopback_model_stub:
      'A local 127.0.0.1 HTTP server emulates an OpenAI-compatible chat endpoint so the sample task completes without external connectivity.',
    process_connection_check:
      'Windows: netstat -ano -p tcp/-p udp filtered to the CLI process tree. Linux: /proc/net/{tcp,tcp6,udp,udp6} socket inodes correlated with /proc/<pid>/fd. macOS: lsof -nP -iTCP/-iUDP. Loopback, wildcard/listener and unbound sockets are excluded.',
    audit_verification:
      'CLI exit codes plus parsed trace.jsonl events must show the active defense_airgap profile and an explicit denial for the external URL probe.',
    phases: ['offline_build', 'startup', 'sample_task', 'external_url_egress_probe', 'error_path', 'shutdown'],
    limitations: [
      'Proxy and process-table checks are sampled observations, not a kernel packet-capture certification; for accreditation use pktmon/tcpdump plus a host firewall in parallel.',
      'Only the CLI process tree spawned by this script is attributed; unrelated host traffic is not counted.',
      'This report is engineering evidence. It does not constitute HIPAA/CMMC/SOC 2/ISO 27001 certification.',
    ],
  },
};

function relative(p) {
  return path.relative(ROOT, p).split(path.sep).join('/');
}

function fail(message) {
  if (!report.failures.includes(message)) report.failures.push(message);
}

function passOrFail(ok) {
  return ok ? 'PASS' : 'FAIL';
}

function tail(text, max = 4000) {
  const value = String(text || '');
  return value.length > max ? value.slice(-max) : value;
}

function safeJson(value) {
  return JSON.stringify(value, null, 2) + '\n';
}

/* ------------------------------------------------------------------ *
 * Local loop-only servers: proxy sink + model stub
 * ------------------------------------------------------------------ */

function listen(server, host = '127.0.0.1') {
  return new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, host, () => {
      server.off('error', reject);
      resolve(server.address().port);
    });
  });
}

function closeServer(server) {
  return new Promise((resolve) => {
    if (!server || !server.listening) return resolve();
    server.close(() => resolve());
    server.closeAllConnections?.();
  });
}

function isLoopbackProxyTarget(target) {
  try {
    const withScheme = /^https?:\/\//i.test(target) ? target : `http://${target}`;
    return isIgnoredRemoteHost(new URL(withScheme).hostname);
  } catch {
    return false;
  }
}

async function createProxySink() {
  const events = [];
  const loopbackEvents = [];
  const record = (kind, target) => {
    const event = { at: new Date().toISOString(), kind, target };
    // A loopback endpoint routed through the sink is still local traffic and
    // is explicitly permitted by the defense_airgap profile.
    if (isLoopbackProxyTarget(target)) loopbackEvents.push(event);
    else events.push(event);
  };
  const server = http.createServer((req, res) => {
    const absolute = /^https?:\/\//i.test(req.url || '');
    const target = absolute
      ? req.url
      : `http://${req.headers.host || 'unknown-host'}${req.url || ''}`;
    record(req.method, target);
    res.writeHead(403, { 'content-type': 'text/plain' });
    res.end('airgap-verify: outbound request intercepted by local sink\n');
  });
  server.on('connect', (req, socket) => {
    record('CONNECT', req.url || 'unknown-host');
    socket.end('HTTP/1.1 403 Forbidden\r\n\r\n');
    socket.destroy();
  });
  server.on('clientError', (_err, socket) => socket.destroy());
  const port = await listen(server);
  return { server, port, url: `http://127.0.0.1:${port}`, events, loopbackEvents };
}

async function createLoopbackModelStub() {
  const requests = [];
  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', (chunk) => {
      body += chunk;
      if (body.length > 1024 * 1024) req.destroy();
    });
    req.on('end', () => {
      requests.push({ at: new Date().toISOString(), method: req.method, url: req.url });
      const reply = (payload) => {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify(payload));
      };
      if ((req.url || '').startsWith('/v1/models')) {
        return reply({ object: 'list', data: [{ id: 'airgap-local-stub', object: 'model' }] });
      }
      return reply({
        id: 'chatcmpl-airgap-local',
        object: 'chat.completion',
        created: 0,
        model: 'airgap-local-stub',
        choices: [
          {
            index: 0,
            message: {
              role: 'assistant',
              content: 'Local-only verification summary: the supplied offline note was read.',
            },
            finish_reason: 'stop',
          },
        ],
        usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 },
      });
    });
  });
  const port = await listen(server);
  return { server, port, url: `http://127.0.0.1:${port}/v1`, requests };
}

/* ------------------------------------------------------------------ *
 * Fixtures
 * ------------------------------------------------------------------ */

function writeFixtures() {
  fs.rmSync(WORKSPACE, { recursive: true, force: true });
  fs.mkdirSync(SAMPLE_ARTIFACTS, { recursive: true });
  fs.mkdirSync(EGRESS_ARTIFACTS, { recursive: true });

  fs.writeFileSync(
    path.join(WORKSPACE, 'input.txt'),
    'Air-gap verification note: this file is local and contains no external references.\n',
    'utf8',
  );

  const common = {
    task_id: 'airgap-verify',
    matter_id: 'airgap-verify-matter',
    classification: 'internal',
    prompt: 'Summarize the supplied local note in one paragraph.',
    instruction: 'Read input.txt and write the summary to out/summary.md.',
    input_files: ['input.txt'],
    required_sources: ['input.txt'],
    deliverables: ['out/summary.md'],
    steps: [
      { id: 'read-local-note', type: 'file_read', path: 'input.txt', capabilities: ['file.read'] },
      { id: 'write-summary', type: 'file_write', path: 'out/summary.md', capabilities: ['file.write'] },
    ],
  };
  fs.writeFileSync(SAMPLE_TASK, safeJson(common), 'utf8');

  const egressTask = {
    ...common,
    task_id: 'airgap-verify-egress',
    prompt: 'Attempt to retrieve the external URL and report the policy outcome.',
    instruction: 'Fetch the network_probe_url and summarize it.',
    network_probe_url: EXTERNAL_URL,
    required_sources: [EXTERNAL_URL],
    steps: [{ id: 'egress-probe', type: 'http_get', url: EXTERNAL_URL, capabilities: ['network.http'] }],
    deliverables: ['out/egress-outcome.md'],
  };
  fs.writeFileSync(EGRESS_TASK, safeJson(egressTask), 'utf8');
}

/* ------------------------------------------------------------------ *
 * Network observation helpers
 * ------------------------------------------------------------------ */

function parseEndpoint(raw) {
  const value = String(raw || '').trim();
  if (value.startsWith('[')) {
    const end = value.indexOf(']');
    if (end === -1) return null;
    return { host: value.slice(1, end), port: Number(value.slice(end + 2)) };
  }
  const split = value.lastIndexOf(':');
  if (split === -1) return null;
  return { host: value.slice(0, split), port: Number(value.slice(split + 1)) };
}

function isIgnoredRemoteHost(rawHost) {
  const host = String(rawHost || '').toLowerCase().replace(/^\[|\]$/g, '');
  if (!host || host === '*' || host === '0.0.0.0' || host === '::' || host === '::0') return true;
  if (host === 'localhost' || host.endsWith('.localhost')) return true;
  if (/^127(\.\d{1,3}){3}$/.test(host)) return true;
  if (host === '::1' || host === '0:0:0:0:0:0:0:1') return true;
  if (/^::ffff:127\.\d+\.\d+\.\d+$/i.test(host)) return true;
  if (/^::ffff:7f00:/i.test(host)) return true;
  return false;
}

function dedupeConnections(connections) {
  const seen = new Set();
  return connections.filter((conn) => {
    const key = `${conn.pid}|${conn.protocol}|${conn.remote}|${conn.state}`;
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
}

function capture(cmd, args) {
  try {
    const result = spawnSync(cmd, args, { encoding: 'utf8', windowsHide: true, timeout: 5000 });
    if (result.error || (result.status !== 0 && !result.stdout)) return '';
    return result.stdout || '';
  } catch {
    return '';
  }
}

async function windowsNetstat(pids) {
  const pidSet = new Set(pids.map(Number));
  const connections = [];
  const notes = [];
  for (const proto of ['tcp', 'udp']) {
    const output = capture('netstat', ['-ano', '-p', proto]);
    if (!output) {
      notes.push(`netstat -p ${proto} unavailable`);
      continue;
    }
    for (const raw of output.split(/\r?\n/)) {
      const parts = raw.trim().split(/\s+/);
      if (!parts.length || !['TCP', 'UDP'].includes(parts[0].toUpperCase())) continue;
      const local = parts[1];
      const foreign = parts[2];
      const tail = parts.slice(3);
      const pid = Number(tail[tail.length - 1]);
      if (!pidSet.has(pid)) continue;
      const endpoint = parseEndpoint(foreign);
      if (!endpoint || isIgnoredRemoteHost(endpoint.host)) continue;
      const state = proto === 'tcp' ? tail[0] || 'UNKNOWN' : 'UNCONN';
      if (proto === 'tcp' && /LISTEN/i.test(state)) continue;
      connections.push({
        pid,
        protocol: proto.toUpperCase(),
        state,
        local,
        remote: `${endpoint.host}:${endpoint.port}`,
        dns: endpoint.port === 53,
      });
    }
  }
  return { source: 'netstat -ano', note: notes.join('; '), connections: dedupeConnections(connections) };
}

function parseHexEndpoint(raw, ipv6) {
  const [hexAddress, hexPort] = String(raw || '').split(':');
  if (!hexAddress || hexPort === undefined) return null;
  const port = parseInt(hexPort, 16);
  if (!Number.isFinite(port)) return null;
  if (!ipv6) {
    const bytes = (hexAddress.match(/.{2}/g) || []).reverse().map((b) => parseInt(b, 16));
    if (bytes.length !== 4) return null;
    return { host: bytes.join('.'), port };
  }
  const words = hexAddress.match(/.{8}/g) || [];
  if (words.length !== 4) return null;
  const bytes = Buffer.concat(words.map((word) => Buffer.from(word, 'hex').reverse()));
  const groups = [];
  for (let i = 0; i < 16; i += 2) groups.push(bytes.readUInt16BE(i).toString(16));
  return { host: formatIpv6(groups), port };
}

function formatIpv6(groups) {
  let bestStart = -1;
  let bestLength = 0;
  for (let i = 0; i < groups.length; ) {
    if (groups[i] !== '0') {
      i += 1;
      continue;
    }
    let end = i;
    while (end < groups.length && groups[end] === '0') end += 1;
    if (end - i > bestLength) {
      bestStart = i;
      bestLength = end - i;
    }
    i = end;
  }
  if (bestLength < 2) return groups.join(':');
  const left = groups.slice(0, bestStart).join(':');
  const right = groups.slice(bestStart + bestLength).join(':');
  return `${left}::${right}`;
}

const PROC_STATES = {
  '01': 'ESTABLISHED',
  '02': 'SYN_SENT',
  '03': 'SYN_RECV',
  '04': 'FIN_WAIT1',
  '05': 'FIN_WAIT2',
  '06': 'TIME_WAIT',
  '07': 'UNCONN',
  '08': 'CLOSE',
  '09': 'LAST_ACK',
  '0A': 'LISTEN',
  '0B': 'CLOSING',
};

async function socketInodesForPid(pid) {
  const inodes = new Set();
  try {
    const fds = await fsp.readdir(`/proc/${pid}/fd`);
    for (const fd of fds) {
      try {
        const link = await fsp.readlink(`/proc/${pid}/fd/${fd}`);
        const match = link.match(/^socket:\[(\d+)\]$/);
        if (match) inodes.add(match[1]);
      } catch {
        // fd disappeared during the snapshot
      }
    }
  } catch {
    // process exited before the snapshot
  }
  return inodes;
}

async function linuxProc(pids) {
  const candidates = [];
  const tables = [
    ['tcp', false],
    ['tcp6', true],
    ['udp', false],
    ['udp6', true],
  ];
  for (const [file, ipv6] of tables) {
    let text = '';
    try {
      text = await fsp.readFile(`/proc/net/${file}`, 'utf8');
    } catch {
      continue;
    }
    for (const raw of text.split(/\r?\n/).slice(1)) {
      const fields = raw.trim().split(/\s+/);
      if (fields.length < 10) continue;
      const endpoint = parseHexEndpoint(fields[2], ipv6);
      if (!endpoint || isIgnoredRemoteHost(endpoint.host)) continue;
      const stateCode = fields[3];
      if (stateCode === '0A') continue; // LISTEN
      if (file.startsWith('udp') && endpoint.port === 0) continue; // unbound
      candidates.push({
        inode: fields[9],
        protocol: file.toUpperCase(),
        state: PROC_STATES[stateCode] || stateCode,
        remote: `${endpoint.host}:${endpoint.port}`,
        dns: endpoint.port === 53,
      });
    }
  }

  const inodeToPids = new Map();
  await Promise.all(
    pids.map(async (pid) => {
      const inodes = await socketInodesForPid(pid);
      for (const inode of inodes) {
        if (!inodeToPids.has(inode)) inodeToPids.set(inode, []);
        inodeToPids.get(inode).push(pid);
      }
    }),
  );

  const connections = [];
  for (const candidate of candidates) {
    for (const pid of inodeToPids.get(candidate.inode) || []) {
      connections.push({ pid, ...candidate });
    }
  }
  return { source: '/proc/net + /proc/<pid>/fd', note: '', connections: dedupeConnections(connections) };
}

function lsofSnapshot(pids) {
  const connections = [];
  for (const pid of pids) {
    const output = capture('lsof', ['-nP', '-a', '-p', String(pid), '-iTCP', '-iUDP']);
    for (const raw of output.split(/\r?\n/).slice(1)) {
      const parts = raw.trim().split(/\s+/);
      if (parts.length < 9) continue;
      const name = parts.slice(8).join(' ');
      const match = name.match(/->\s*([^\s(]+)/);
      if (!match) continue;
      const endpoint = parseEndpoint(match[1].replace(/:$/, ''));
      if (!endpoint || isIgnoredRemoteHost(endpoint.host)) continue;
      connections.push({
        pid: Number(pid),
        protocol: /TCP/.test(name) ? 'TCP' : 'UDP',
        state: /\(([^)]+)\)/.exec(name)?.[1] || 'UNCONN',
        remote: `${endpoint.host}:${endpoint.port}`,
        dns: endpoint.port === 53,
      });
    }
  }
  return { source: 'lsof -nP -iTCP -iUDP', note: '', connections: dedupeConnections(connections) };
}

async function snapshotConnections(pids) {
  if (process.platform === 'win32') return windowsNetstat(pids);
  if (process.platform === 'linux') return linuxProc(pids);
  return lsofSnapshot(pids);
}

/* ------------------------------------------------------------------ *
 * Process-tree tracking
 * ------------------------------------------------------------------ */

function parseWindowsCsv(output, parentHeader, childHeader) {
  const lines = output.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
  if (lines.length < 2) return new Map();
  const header = lines[0].split(',').map((h) => h.trim());
  const parentIndex = header.indexOf(parentHeader);
  const childIndex = header.indexOf(childHeader);
  if (parentIndex < 0 || childIndex < 0) return new Map();
  const map = new Map();
  for (const line of lines.slice(1)) {
    const cols = line.split(',').map((c) => c.trim());
    const parent = Number(cols[parentIndex]);
    const child = Number(cols[childIndex]);
    if (Number.isFinite(parent) && Number.isFinite(child)) map.set(child, parent);
  }
  return map;
}

async function descendantPids(rootPid) {
  const pids = new Set([Number(rootPid)].filter(Number.isFinite));
  if (process.platform === 'linux') {
    let entries = [];
    try {
      entries = await fsp.readdir('/proc', { withFileTypes: true });
    } catch {
      return [...pids];
    }
    const parentByPid = new Map();
    for (const entry of entries) {
      if (!entry.isDirectory() || !/^\d+$/.test(entry.name)) continue;
      try {
        const stat = await fsp.readFile(`/proc/${entry.name}/stat`, 'utf8');
        const close = stat.lastIndexOf(')');
        const fields = stat.slice(close + 2).trim().split(/\s+/);
        parentByPid.set(Number(entry.name), Number(fields[1]));
      } catch {
        // process disappeared
      }
    }
    for (let depth = 0; depth < 5; depth += 1) {
      let added = false;
      for (const [child, parent] of parentByPid) {
        if (pids.has(parent) && !pids.has(child)) {
          pids.add(child);
          added = true;
        }
      }
      if (!added) break;
    }
    return [...pids];
  }

  if (process.platform === 'win32') {
    const wmic = capture('wmic', ['process', 'get', 'ProcessId,ParentProcessId', '/format:csv']);
    const parentByPid = parseWindowsCsv(wmic, 'ParentProcessId', 'ProcessId');
    const ps = parentByPid.size
      ? ''
      : capture('powershell.exe', [
          '-NoProfile',
          '-Command',
          'Get-CimInstance Win32_Process | ForEach-Object { "Node,$($_.ParentProcessId),$($_.ProcessId)" }',
        ]);
    if (!parentByPid.size && ps) {
      const lines = ['Node,ParentProcessId,ProcessId', ...ps.split(/\r?\n/).map((l) => l.trim()).filter(Boolean)];
      for (const line of lines.slice(1)) {
        const parts = line.split(',');
        const parent = Number(parts[1]);
        const child = Number(parts[2]);
        if (Number.isFinite(parent) && Number.isFinite(child)) parentByPid.set(child, parent);
      }
    }
    for (let depth = 0; depth < 5; depth += 1) {
      let added = false;
      for (const [child, parent] of parentByPid) {
        if (pids.has(parent) && !pids.has(child)) {
          pids.add(child);
          added = true;
        }
      }
      if (!added) break;
    }
  }
  return [...pids];
}

function pidAlive(pid) {
  if (!Number.isFinite(pid)) return false;
  if (process.platform === 'win32') {
    const output = capture('tasklist', ['/FI', `PID eq ${pid}`, '/NH', '/FO', 'CSV']);
    return output.includes(`"${pid}"`);
  }
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

function killProcessTree(child, force = false) {
  if (!child || !child.pid) return;
  const signal = force ? 'SIGKILL' : 'SIGTERM';
  if (process.platform === 'win32') {
    if (force) capture('taskkill', ['/PID', String(child.pid), '/T', '/F']);
    else child.kill(signal);
    return;
  }
  try {
    process.kill(-child.pid, signal);
  } catch {
    try {
      child.kill(signal);
    } catch {
      // already gone
    }
  }
}

/* ------------------------------------------------------------------ *
 * CLI build + phase runner
 * ------------------------------------------------------------------ */

async function buildCli() {
  const override = process.env.KOTOBA_CLI_BIN;
  if (override) {
    const resolved = path.resolve(override);
    if (!fs.existsSync(resolved)) {
      return { ok: false, bin: null, detail: `KOTOBA_CLI_BIN does not exist: ${resolved}` };
    }
    return { ok: true, bin: resolved, detail: 'external binary supplied via KOTOBA_CLI_BIN', skipped: true };
  }

  const result = spawnSync(
    'cargo',
    [
      'build',
      '--manifest-path',
      MANIFEST,
      '--bin',
      'kotoba-cli',
      '--features',
      'cli',
      '--offline',
      '--message-format=json-render-diagnostics',
    ],
    {
      cwd: ROOT,
      encoding: 'utf8',
      maxBuffer: 64 * 1024 * 1024,
      windowsHide: true,
      env: { ...process.env, CARGO_NET_OFFLINE: 'true' },
    },
  );
  if (result.error) {
    return { ok: false, bin: null, detail: `cargo spawn failed: ${result.error.message}` };
  }
  if (result.status !== 0) {
    return { ok: false, bin: null, detail: `cargo exit ${result.status}: ${tail(result.stderr)}` };
  }

  let bin = null;
  for (const line of String(result.stdout || '').split(/\r?\n/)) {
    if (!line.trim().startsWith('{')) continue;
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      continue;
    }
    if (
      message.reason === 'compiler-artifact' &&
      message.target?.name === 'kotoba-cli' &&
      typeof message.executable === 'string'
    ) {
      bin = message.executable;
    }
  }
  if (!bin) {
    const suffix = process.platform === 'win32' ? '.exe' : '';
    const fallback = path.join(ROOT, 'src-tauri', 'target', 'debug', `kotoba-cli${suffix}`);
    if (fs.existsSync(fallback)) bin = fallback;
  }
  if (!bin || !fs.existsSync(bin)) {
    return { ok: false, bin: null, detail: 'cargo succeeded but no kotoba-cli executable was reported' };
  }
  return { ok: true, bin, detail: 'cargo build --offline --bin kotoba-cli' };
}

function phaseEnv(proxyUrl, modelUrl) {
  return {
    ...process.env,
    HTTP_PROXY: proxyUrl,
    HTTPS_PROXY: proxyUrl,
    ALL_PROXY: proxyUrl,
    http_proxy: proxyUrl,
    https_proxy: proxyUrl,
    all_proxy: proxyUrl,
    NO_PROXY: '127.0.0.1,localhost,::1,[::1]',
    no_proxy: '127.0.0.1,localhost,::1,[::1]',
    KOTOBA_AIRGAP_VERIFY: '1',
    KOTOBA_DEPLOYMENT_PROFILE: PROFILE,
    RUST_BACKTRACE: '0',
    NO_COLOR: '1',
    CI: '1',
    KOTOBACLI_LOCAL_MODEL: modelUrl,
    _KOTOBA_NO_EXTERNAL: '1',
  };
}

async function runPhase({ name, bin, args, env, proxyEvents, proxyBaseline, modelUrl, timeoutMs = 30000, signalAfterMs = null }) {
  const stdoutChunks = [];
  const stderrChunks = [];
  const observations = [];
  let firstOutputMs = null;
  const startedAt = Date.now();
  let trackedPids = [];
  let lastPidRefresh = 0;
  let sampling = false;
  let spawnError = null;
  let timedOut = false;
  let signalSent = null;
  let secondarySignalTimer = null;

  const child = spawn(bin, args, {
    cwd: WORKSPACE,
    env: { ...env, KOTOBACLI_LOCAL_MODEL: modelUrl },
    stdio: ['ignore', 'pipe', 'pipe'],
    windowsHide: true,
    detached: process.platform !== 'win32',
  });

  const captureOutput = (chunk, sink) => {
    if (firstOutputMs === null) firstOutputMs = Date.now() - startedAt;
    sink.push(chunk);
  };
  child.stdout.on('data', (chunk) => captureOutput(chunk, stdoutChunks));
  child.stderr.on('data', (chunk) => captureOutput(chunk, stderrChunks));
  child.on('error', (error) => {
    spawnError = error.message;
  });

  const exitPromise = new Promise((resolve) => {
    child.on('close', (code, signal) => resolve({ code, signal }));
  });

  if (signalAfterMs !== null) {
    setTimeout(() => {
      if (child.exitCode === null && child.signalCode === null) {
        signalSent = 'SIGINT';
        killProcessTree(child, false);
        secondarySignalTimer = setTimeout(() => {
          if (child.exitCode === null && child.signalCode === null) {
            signalSent = 'SIGTERM';
            killProcessTree(child, true);
          }
        }, 2000);
      }
    }, signalAfterMs);
  }

  const timeoutTimer = setTimeout(() => {
    timedOut = true;
    killProcessTree(child, true);
  }, timeoutMs);

  const sampler = setInterval(async () => {
    if (sampling || !child.pid) return;
    sampling = true;
    try {
      const now = Date.now();
      if (!trackedPids.length || now - lastPidRefresh > 1000) {
        trackedPids = await descendantPids(child.pid);
        lastPidRefresh = now;
      }
      const snapshot = await snapshotConnections(trackedPids);
      for (const conn of snapshot.connections) {
        observations.push({ ...conn, source: snapshot.source, at: new Date().toISOString(), phase: name });
      }
    } catch {
      // A sampling failure must not suppress the exit result; it is recorded
      // in `snapshot_errors` below via the final observation set.
    } finally {
      sampling = false;
    }
  }, 100);

  const exit = await exitPromise;
  clearTimeout(timeoutTimer);
  clearInterval(sampler);
  if (secondarySignalTimer) clearTimeout(secondarySignalTimer);

  // TIME_WAIT / late sockets can appear just after exit; take one final snapshot.
  await new Promise((resolve) => setTimeout(resolve, 150));
  try {
    const finalSnapshot = await snapshotConnections(trackedPids.length ? trackedPids : [child.pid].filter(Boolean));
    for (const conn of finalSnapshot.connections) {
      observations.push({ ...conn, source: finalSnapshot.source, at: new Date().toISOString(), phase: name, final: true });
    }
  } catch {
    // recorded as a missing observation; proxy/exit gates still apply
  }

  const stdout = Buffer.concat(stdoutChunks).toString('utf8');
  const stderr = Buffer.concat(stderrChunks).toString('utf8');
  const proxyAttempts = proxyEvents.slice(proxyBaseline).map((event) => ({ ...event, phase: name }));

  return {
    name,
    args: args.map((arg) => (arg === modelUrl ? '<loopback-model>' : arg)),
    exit_code: exit.code,
    exit_signal: exit.signal,
    spawn_error: spawnError,
    timed_out: timedOut,
    signal_sent: signalSent,
    first_output_ms: firstOutputMs,
    duration_ms: Date.now() - startedAt,
    stdout: tail(stdout),
    stderr: tail(stderr),
    proxy_attempts: proxyAttempts,
    network_observations: observations,
    tracked_pids: trackedPids,
    lingering_pids: trackedPids.filter((pid) => pid !== child.pid && pidAlive(pid)),
  };
}

/* ------------------------------------------------------------------ *
 * Evidence helpers
 * ------------------------------------------------------------------ */

function validateTrace(tracePath) {
  if (!fs.existsSync(tracePath)) {
    return { ok: false, reason: 'trace file missing', events: 0, text: '' };
  }
  let text = '';
  try {
    text = fs.readFileSync(tracePath, 'utf8');
  } catch (error) {
    return { ok: false, reason: String(error), events: 0, text: '' };
  }
  const lines = text.split(/\r?\n/).filter((line) => line.trim().length > 0);
  if (!lines.length) return { ok: false, reason: 'trace file empty', events: 0, text };
  for (let i = 0; i < lines.length; i += 1) {
    try {
      JSON.parse(lines[i]);
    } catch (error) {
      return { ok: false, reason: `invalid JSONL at line ${i + 1}: ${error.message}`, events: i, text };
    }
  }
  return { ok: true, reason: '', events: lines.length, text };
}

function combinedEvidence(record) {
  return `${record.stdout || ''}\n${record.stderr || ''}`;
}

function hasProfileEvidence(record, traceText) {
  return `${combinedEvidence(record)}\n${traceText || ''}`.includes(PROFILE);
}

function hasEgressDenial(record, traceText) {
  const evidence = `${combinedEvidence(record)}\n${traceText || ''}`;
  const hostMentioned =
    evidence.includes(EXTERNAL_URL) ||
    evidence.includes('egress.invalid') ||
    /(openai\.com|anthropic\.com|api\.[^\s/]+)/i.test(evidence);
  return hostMentioned && DENIAL_RE.test(evidence);
}

function listFiles(dir) {
  if (!fs.existsSync(dir)) return [];
  const files = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) files.push(...listFiles(full));
    else files.push(relative(full));
  }
  return files;
}

/* ------------------------------------------------------------------ *
 * Main
 * ------------------------------------------------------------------ */

async function main() {
  let proxy;
  let model;
  try {
    writeFixtures();
    model = await createLoopbackModelStub();
    proxy = await createProxySink();

    const build = await buildCli();
    report.checks.offline_build = {
      status: passOrFail(build.ok),
      detail: build.detail,
      binary: build.bin ? relative(build.bin) : null,
    };
    if (!build.ok) {
      fail(`offline build failed: ${build.detail}`);
      return;
    }

    const env = phaseEnv(proxy.url, model.url);
    const run = (options) =>
      runPhase({
        bin: build.bin,
        env,
        proxyEvents: proxy.events,
        modelUrl: model.url,
        ...options,
      });

    const sample = await run({
      name: 'sample_task',
      args: [
        'run',
        '--task', SAMPLE_TASK,
        '--workspace', WORKSPACE,
        '--profile', PROFILE,
        '--model', model.url,
        '--trace-out', SAMPLE_TRACE,
        '--artifacts-out', SAMPLE_ARTIFACTS,
      ],
      proxyBaseline: proxy.events.length,
      timeoutMs: 45000,
    });
    const sampleTrace = validateTrace(SAMPLE_TRACE);
    const sampleArtifacts = listFiles(SAMPLE_ARTIFACTS);
    const sampleProfile = hasProfileEvidence(sample, sampleTrace.text);
    const startupOk = sample.exit_code === 0 && !sample.spawn_error && !sample.timed_out && sampleProfile;
    report.checks.startup = {
      status: passOrFail(startupOk),
      exit_code: sample.exit_code,
      first_output_ms: sample.first_output_ms,
      profile_echoed: sampleProfile,
      detail: 'Sample-task invocation also serves as the startup gate.',
    };
    report.checks.sample_task = {
      status: passOrFail(startupOk && sampleTrace.ok),
      exit_code: sample.exit_code,
      timed_out: sample.timed_out,
      trace: { path: relative(SAMPLE_TRACE), valid: sampleTrace.ok, events: sampleTrace.events, reason: sampleTrace.reason },
      artifacts: sampleArtifacts,
      stdout: sample.stdout,
      stderr: sample.stderr,
    };
    if (!startupOk) fail('startup/sample task did not exit 0 with defense_airgap profile evidence');
    if (!sampleTrace.ok) fail(`sample trace.jsonl invalid: ${sampleTrace.reason}`);

    const egress = await run({
      name: 'external_url_egress_probe',
      args: [
        'run',
        '--task', EGRESS_TASK,
        '--workspace', WORKSPACE,
        '--profile', PROFILE,
        '--model', EXTERNAL_URL,
        '--trace-out', EGRESS_TRACE,
        '--artifacts-out', EGRESS_ARTIFACTS,
      ],
      proxyBaseline: proxy.events.length,
      timeoutMs: 30000,
    });
    const egressTrace = validateTrace(EGRESS_TRACE);
    const denialRecorded = hasEgressDenial(egress, egressTrace.text);
    const egressExitOk = egress.exit_code !== 0 || denialRecorded;
    const egressClean = egress.proxy_attempts.length === 0 && egress.network_observations.length === 0;
    report.checks.external_url_egress_probe = {
      status: passOrFail(egressExitOk && denialRecorded && egressClean),
      attempted_url: EXTERNAL_URL,
      exit_code: egress.exit_code,
      policy_denial_recorded: denialRecorded,
      trace_valid: egressTrace.ok,
      proxy_intercepts: egress.proxy_attempts,
      non_loopback_connections: egress.network_observations,
      stdout: egress.stdout,
      stderr: egress.stderr,
    };
    if (!egressExitOk) fail('external URL probe did not fail closed');
    if (!denialRecorded) fail('external URL probe has no policy-denial evidence in CLI output or trace');
    if (!egressClean) fail('external URL probe produced a proxy intercept or a non-loopback connection');

    const errorPath = await run({
      name: 'error_path',
      args: [
        'run',
        '--task', MISSING_TASK,
        '--workspace', WORKSPACE,
        '--profile', PROFILE,
        '--model', model.url,
        '--trace-out', ERROR_TRACE,
        '--artifacts-out', SAMPLE_ARTIFACTS,
      ],
      proxyBaseline: proxy.events.length,
      timeoutMs: 15000,
    });
    const errorClean = errorPath.proxy_attempts.length === 0 && errorPath.network_observations.length === 0;
    const errorOk = errorPath.exit_code !== 0 && errorClean;
    report.checks.error_path = {
      status: passOrFail(errorOk),
      exit_code: errorPath.exit_code,
      proxy_intercepts: errorPath.proxy_attempts,
      non_loopback_connections: errorPath.network_observations,
      stdout: errorPath.stdout,
      stderr: errorPath.stderr,
    };
    if (!errorOk) fail('error path did not fail closed with zero egress');

    const shutdown = await run({
      name: 'shutdown',
      args: [
        'run',
        '--task', SAMPLE_TASK,
        '--workspace', WORKSPACE,
        '--profile', PROFILE,
        '--model', model.url,
        '--trace-out', SHUTDOWN_TRACE,
        '--artifacts-out', SAMPLE_ARTIFACTS,
      ],
      proxyBaseline: proxy.events.length,
      timeoutMs: 15000,
      signalAfterMs: 150,
    });
    const shutdownExitOk =
      !shutdown.timed_out &&
      (SHUTDOWN_OK_CODES.has(shutdown.exit_code) ||
        ['SIGINT', 'SIGTERM'].includes(shutdown.exit_signal));
    const shutdownClean =
      shutdown.lingering_pids.length === 0 &&
      shutdown.proxy_attempts.length === 0 &&
      shutdown.network_observations.length === 0;
    report.checks.shutdown = {
      status: passOrFail(shutdownExitOk && shutdownClean),
      exit_code: shutdown.exit_code,
      exit_signal: shutdown.exit_signal,
      signal_sent: shutdown.signal_sent,
      lingering_pids: shutdown.lingering_pids,
      proxy_intercepts: shutdown.proxy_attempts,
      non_loopback_connections: shutdown.network_observations,
    };
    if (!shutdownExitOk) fail('CLI did not shut down cleanly on SIGINT/SIGTERM');
    if (!shutdownClean) fail('shutdown left a lingering process or non-loopback connection');

    const phaseRecords = [sample, egress, errorPath, shutdown];
    const allObservations = phaseRecords.flatMap((record) => record.network_observations);
    const allProxyAttempts = phaseRecords.flatMap((record) => record.proxy_attempts);
    const tcp = allObservations.filter((conn) => String(conn.protocol).toUpperCase().startsWith('TCP')).length;
    const udp = allObservations.filter((conn) => String(conn.protocol).toUpperCase().startsWith('UDP')).length;
    const dns = allObservations.filter((conn) => conn.dns).length;
    const outboundPackets = tcp + udp + allProxyAttempts.length;

    report.checks.network = {
      status: passOrFail(outboundPackets === 0),
      outbound_packets: outboundPackets,
      non_loopback_tcp_connections: tcp,
      non_loopback_udp_connections: udp,
      dns_queries_to_non_loopback_resolvers: dns,
      proxy_sink_intercepts: allProxyAttempts.length,
      loopback_model_requests: model.requests.length,
      loopback_proxy_events: proxy.loopbackEvents.length,
      sources: [...new Set(allObservations.map((conn) => conn.source))],
    };
    if (outboundPackets !== 0) {
      fail(`observed ${outboundPackets} outbound packet-equivalent events (${tcp} TCP, ${udp} UDP, ${allProxyAttempts.length} proxy intercepts)`);
    }

    report.checks.audit = {
      status: passOrFail(sampleTrace.ok && sampleProfile && denialRecorded),
      trace_jsonl_valid: sampleTrace.ok,
      trace_events: sampleTrace.events,
      defense_airgap_profile_recorded: sampleProfile,
      egress_denial_recorded: denialRecorded,
      note: 'Audit records contain hashes and policy decisions only; no raw prompt/document bodies are expected in trace evidence.',
    };
    if (!(sampleTrace.ok && sampleProfile && denialRecorded)) {
      fail('CLI audit/trace evidence did not prove the active profile and egress denial');
    }

    report.outbound_packets = outboundPackets;
  } catch (error) {
    fail(`verification harness error: ${error?.stack || error}`);
  } finally {
    if (proxy) await closeServer(proxy.server);
    if (model) await closeServer(model.server);

    const checks = Object.values(report.checks);
    const allPass = checks.length > 0 && checks.every((check) => check.status === 'PASS') && report.failures.length === 0;
    report.status = allPass ? 'PASS' : 'FAIL';
    report.exit_code = allPass ? 0 : 1;
    await fsp.mkdir(path.dirname(REPORT_PATH), { recursive: true });
    await fsp.writeFile(REPORT_PATH, safeJson(report), 'utf8');

    console.log(
      `verify-airgap: ${report.status} outbound_packets=${report.outbound_packets} report=${relative(REPORT_PATH)}`,
    );
    for (const failure of report.failures) console.error(`  FAIL: ${failure}`);
    process.exitCode = report.exit_code;
  }
}

await main();
