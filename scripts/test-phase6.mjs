import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(__dirname, "..");

async function loadTsModule(relPath) {
  const source = fs.readFileSync(path.join(root, relPath), "utf8");
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: {
      module: ts.ModuleKind.ESNext,
      target: ts.ScriptTarget.ES2022,
      isolatedModules: true,
    },
    fileName: relPath,
  });
  const encoded = Buffer.from(outputText, "utf8").toString("base64");
  return import(`data:text/javascript;base64,${encoded}`);
}

const workflows = await loadTsModule("src/lib/workflows.ts");
const syncInbox = await loadTsModule("src/lib/syncInbox.ts");

let passed = 0;
function run(name, fn) {
  fn();
  passed += 1;
  console.log(`  PASS  ${name}`);
}

console.log("Running Kotoba Phase 6 Tests (F01-F04)");

run("f01_workflow_placeholders_preview_and_overwrite", () => {
  const wf = workflows.createWorkflow({
    id: "wf-weekly",
    name: "Weekly Report",
    promptSequence: ["Summarize {{topic}} for {{audience}}"],
    projectInstructions: "Keep concise",
    variableDefs: [
      { name: "topic", required: true },
      { name: "audience", defaultValue: "team" },
    ],
    sourceBindings: [
      { id: "src-1", label: "Notes", path: "notes/weekly.md", kind: "file", required: true },
    ],
  });
  assert.deepEqual(workflows.listPlaceholderNames(wf.promptSequence), ["topic", "audience"]);
  const previewOk = workflows.resolveWorkflowPreview(wf, { topic: "{{audience}}" });
  assert.equal(previewOk.ok, true);
  assert.equal(previewOk.resolvedPrompts[0], "Summarize {{audience}} for team");

  const previewMissing = workflows.resolveWorkflowPreview(wf, {});
  assert.equal(previewMissing.ok, false);
  assert.ok(previewMissing.missingRequired.includes("topic"));

  const blockedModified = workflows.assessWorkflowOutputs(
    [
      {
        path: "reports/weekly.md",
        exists: true,
        existingHash: "user-edit-hash",
        lastRunHash: "run-1-hash",
      },
    ],
    "only-if-unmodified-since-last-run",
  );
  assert.equal(blockedModified.decision, "block");
  assert.equal(blockedModified.checks[0].action, "blocked-modified");
});

run("f02_schedule_dst_missed_runs_dedupe_and_redaction", () => {
  assert.equal(workflows.isValidTimeZone("America/New_York"), true);
  assert.equal(workflows.isValidTimeZone("Not/A_Zone"), false);
  const key1 = workflows.makeRunDeduplicationKey({ taskId: "task-1", scheduledForMs: 1_700_000_000_000 });
  const key2 = workflows.makeRunDeduplicationKey({ taskId: "task-1", scheduledForMs: 1_700_000_000_000 });
  assert.equal(key1, key2);
  assert.equal(workflows.isDuplicateRunKey(new Set([key2]), key1), true);

  const redacted = workflows.buildPrivateNotificationPreview(
    { title: "Secret sk-1234567890abcdef", body: "Contact alice@example.com at C:\\Users\\Alice\\doc.md" },
    { showContent: false },
  );
  assert.equal(redacted.contentShown, false);
  assert.equal(redacted.title.includes("sk-"), false);
  assert.equal(redacted.body.includes("alice@example.com"), false);
  assert.equal(redacted.body.includes("Alice"), false);

  const shown = workflows.redactSensitiveText("Bearer abc123secret token from alice@example.com");
  assert.equal(shown.includes("abc123secret"), false);
  assert.equal(shown.includes("alice@example.com"), false);
});

run("f03_sync_policy_key_recovery_and_three_way_conflict_preservation", () => {
  assert.equal(syncInbox.SYNC_DESIGN.optInDefault, false);
  assert.equal(syncInbox.SYNC_DESIGN.payloadsEncrypted, true);
  assert.equal(syncInbox.isSyncEligible({ category: "credentials" }), false);
  assert.equal(syncInbox.isSyncEligible({ category: "temporary-session" }), false);

  const disabled = syncInbox.assessSyncReadiness(
    {
      enabled: false,
      key: { enrolled: false, backupConfirmed: false, lastVerifiedAtMs: null, revokedAtMs: null },
      thisDeviceId: "dev-1",
      devices: [{ deviceId: "dev-1", label: "PC", trusted: true, revokedAtMs: null }],
    },
    10_000,
  );
  assert.equal(disabled.status, "disabled-local-only");
  assert.equal(disabled.localUsable, true);
  assert.equal(syncInbox.canUseLocally({ enabled: false }), true);

  const merged = syncInbox.mergeThreeWay(
    { id: "doc-1", value: { title: "base" }, updatedAtMs: 100, deviceId: "dev-a", deleted: false },
    { id: "doc-1", value: { title: "local" }, updatedAtMs: 200, deviceId: "dev-a", deleted: false },
    { id: "doc-1", value: { title: "remote" }, updatedAtMs: 210, deviceId: "dev-b", deleted: false },
  );
  assert.equal(merged.kind, "conflict-preserved");
  assert.ok(merged.conflict);
  assert.equal(merged.primary.value.title, "remote");
  assert.equal(merged.conflict.preserved.value.title, "local");
});

run("f04_mobile_capture_dedupe_recovery_and_device_revocation", () => {
  const item = syncInbox.createCaptureItem({
    id: "cap-1",
    kind: "text",
    text: "Buy milk and bread",
    target: { type: "inbox" },
    sourceDeviceId: "phone-1",
    now: 1000,
  });
  assert.equal(item.status, "queued");
  const dupItem = syncInbox.createCaptureItem({
    id: "cap-2",
    kind: "text",
    text: "Buy milk and bread",
    target: { type: "inbox" },
    sourceDeviceId: "phone-1",
    now: 2000,
  });
  const dupCheck = syncInbox.enqueueCapture([item], dupItem);
  assert.equal(dupCheck.duplicateOf?.id, "cap-1");
  assert.equal(dupCheck.queue.length, 1);

  const part = syncInbox.partitionByDeviceAuthorization([item], []);
  assert.equal(part.authorized.length, 0);
  assert.equal(part.held.length, 1);
});

console.log(`All ${passed} Phase 6 tests passed.`);
