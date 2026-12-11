#!/usr/bin/env node
/**
 * Kotoba update asset signer (release-only).
 *
 * Signs each selected installer asset with the Ed25519 private key in
 * `KOTOBA_UPDATE_SIGNING_KEY` (GitHub secret, unencrypted PKCS#8 PEM,
 * `-----BEGIN PRIVATE KEY-----`) and writes a `<asset>.sig.json` sidecar
 * next to it. The Rust updater (`src-tauri/src/updater/mod.rs`) verifies
 * that sidecar against the compile-time public key
 * `KOTOBA_UPDATE_PUBLIC_KEY_HEX` (raw 32-byte hex, GitHub *variable*)
 * before it will download or launch anything.
 *
 * Canonical signed message (must match Rust exactly):
 *   KotobaUpdate/v1\n<version>\n<asset_name>\n<sha256hex>\n
 * where <version> is the release tag without a leading `v`
 * (e.g. `1.2.3`) and <sha256hex> is the lowercase hex SHA-256 of the
 * exact asset bytes.
 *
 * Usage:
 *   KOTOBA_UPDATE_SIGNING_KEY='-----BEGIN PRIVATE KEY-----...' \
 *   node scripts/sign-update-assets.mjs --tag v1.2.3 --dir release-assets
 *   node scripts/sign-update-assets.mjs --tag v1.2.3 release-assets/Kotoba_1.2.3_x64-setup.exe
 *   node scripts/sign-update-assets.mjs --self-test
 *
 * Exit code is non-zero (fail closed) on any missing key, malformed key,
 * missing asset, or signature self-verification failure. Nothing is
 * written for a file whose signature does not self-verify.
 */
import crypto from "node:crypto";
import fs from "node:fs";
import fsp from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const SCHEMA = "kotoba-update/1";
export const ALGORITHM = "ed25519";
const CANONICAL_PREFIX = "KotobaUpdate/v1";

export function normalizeVersion(tagOrVersion) {
  const raw = String(tagOrVersion ?? "").trim();
  const version = raw.startsWith("v") ? raw.slice(1) : raw;
  if (!/^\d+\.\d+\.\d+$/.test(version)) {
    throw new Error(`invalid release version ${JSON.stringify(tagOrVersion)} (expected e.g. v1.2.3)`);
  }
  return version;
}

export function canonicalMessage(version, assetName, sha256Hex) {
  return `${CANONICAL_PREFIX}\n${version}\n${assetName}\n${sha256Hex}\n`;
}

export function isLowerSha256Hex(value) {
  return typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
}

export function isInstallerAssetName(name) {
  const lower = path.basename(name).toLowerCase();
  if (lower.endsWith(".sig.json")) return false;
  return (
    lower.endsWith(".msi") ||
    lower.endsWith("-setup.exe") ||
    lower.endsWith(".exe") ||
    lower.endsWith(".dmg") ||
    lower.endsWith(".appimage") ||
    lower.endsWith(".deb") ||
    lower.endsWith(".rpm")
  );
}

/**
 * Normalize a pasted PEM: trim overall, drop blank lines (some paste
 * paths insert one before the END line, which OpenSSL rejects), and
 * ensure exactly one trailing newline. Only unencrypted PKCS#8
 * (`BEGIN PRIVATE KEY`) is accepted; encrypted or OpenSSH keys fail
 * closed with an actionable message.
 */
export function normalizePrivateKeyPem(raw) {
  if (typeof raw !== "string" || !raw.trim()) {
    throw new Error(
      "KOTOBA_UPDATE_SIGNING_KEY is not set (expected an unencrypted PKCS#8 Ed25519 PEM: -----BEGIN PRIVATE KEY----- ...)",
    );
  }
  const lines = raw
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0);
  if (lines[0] !== "-----BEGIN PRIVATE KEY-----" || lines[lines.length - 1] !== "-----END PRIVATE KEY-----") {
    throw new Error(
      "KOTOBA_UPDATE_SIGNING_KEY must be an unencrypted PKCS#8 PEM (-----BEGIN PRIVATE KEY-----); OpenSSH/encrypted keys are not accepted",
    );
  }
  return `${lines.join("\n")}\n`;
}

export function loadPrivateKey(rawPem) {
  const pem = normalizePrivateKeyPem(rawPem);
  let key;
  try {
    key = crypto.createPrivateKey({ key: pem, format: "pem" });
  } catch {
    throw new Error("KOTOBA_UPDATE_SIGNING_KEY is not a parseable PEM private key");
  }
  if (key.asymmetricKeyType !== "ed25519") {
    throw new Error(`KOTOBA_UPDATE_SIGNING_KEY must be Ed25519, got ${key.asymmetricKeyType ?? "unknown"}`);
  }
  return key;
}

/** Raw 32-byte public key hex (for KOTOBA_UPDATE_PUBLIC_KEY_HEX). */
export function publicKeyHexFromPrivate(privateKey) {
  const spki = crypto.createPublicKey(privateKey).export({ type: "spki", format: "der" });
  // SPKI for Ed25519 is a fixed 12-byte header + 32-byte raw key.
  return Buffer.from(spki.subarray(spki.length - 32)).toString("hex");
}

export function signCanonical(privateKey, message) {
  return crypto.sign(null, Buffer.from(message, "utf8"), privateKey);
}

export function verifyCanonical(publicKeyOrPrivate, message, signatureBytes) {
  const pub = publicKeyOrPrivate.type === "public" ? publicKeyOrPrivate : crypto.createPublicKey(publicKeyOrPrivate);
  return crypto.verify(null, Buffer.from(message, "utf8"), pub, Buffer.from(signatureBytes));
}

function loadPublicKey(publicHex) {
  const raw = publicHex?.trim().toLowerCase();
  if (!raw || !isLowerSha256Hex(raw) || /^0+$/.test(raw)) {
    throw new Error("KOTOBA_UPDATE_PUBLIC_KEY_HEX must contain a nonzero, 32-byte Ed25519 public key");
  }
  const ed25519SpkiPrefix = Buffer.from("302a300506032b6570032100", "hex");
  return crypto.createPublicKey({
    key: Buffer.concat([ed25519SpkiPrefix, Buffer.from(raw, "hex")]),
    format: "der",
    type: "spki",
  });
}

async function verifyAssetFile(publicKey, version, filePath) {
  const name = path.basename(filePath);
  const manifest = JSON.parse(await fsp.readFile(`${filePath}.sig.json`, "utf8"));
  if (
    manifest.schema !== SCHEMA || manifest.algorithm !== ALGORITHM ||
    manifest.version !== version || manifest.asset_name !== name ||
    !isLowerSha256Hex(manifest.sha256) || !/^[0-9a-f]{128}$/.test(manifest.signature ?? "")
  ) {
    throw new Error(`Invalid signature manifest for ${name}`);
  }
  const digest = await sha256FileHex(filePath);
  if (digest !== manifest.sha256 || !verifyCanonical(
    publicKey, canonicalMessage(version, name, digest), Buffer.from(manifest.signature, "hex"),
  )) {
    throw new Error(`Signature or digest verification failed for ${name}`);
  }
}

export async function sha256FileHex(filePath) {
  const hash = crypto.createHash("sha256");
  for await (const chunk of fs.createReadStream(filePath)) {
    hash.update(chunk);
  }
  return hash.digest("hex");
}

export async function signAssetFile(privateKey, version, filePath) {
  const assetName = path.basename(filePath);
  if (!isInstallerAssetName(assetName)) {
    throw new Error(`refusing to sign non-installer asset: ${assetName}`);
  }
  const sha256 = await sha256FileHex(filePath);
  const message = canonicalMessage(version, assetName, sha256);
  const signature = signCanonical(privateKey, message);
  // Self-verify before anything is written: a sidecar that does not
  // verify under the public half of this very key must never ship.
  if (!verifyCanonical(privateKey, message, signature)) {
    throw new Error(`signature self-verification failed for ${assetName}; refusing to write sidecar`);
  }
  const manifest = {
    schema: SCHEMA,
    algorithm: ALGORITHM,
    version,
    asset_name: assetName,
    sha256,
    signature: Buffer.from(signature).toString("hex"),
  };
  const sidecarPath = `${filePath}.sig.json`;
  await fsp.writeFile(sidecarPath, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
  return { manifest, sidecarPath };
}

async function collectFiles({ dir, explicit }) {
  if (explicit.length > 0) return explicit;
  const entries = await fsp.readdir(dir, { withFileTypes: true });
  return entries
    .filter((e) => e.isFile() && isInstallerAssetName(e.name))
    .map((e) => path.join(dir, e.name))
    .sort();
}

function requirePlatforms(files) {
  const names = files.map((f) => path.basename(f).toLowerCase());
  const need = [
    ["Windows MSI (.msi)", (n) => n.endsWith(".msi")],
    ["Windows NSIS (.exe)", (n) => n.endsWith(".exe")],
    ["macOS (.dmg)", (n) => n.endsWith(".dmg")],
    ["Linux AppImage (.AppImage)", (n) => n.endsWith(".appimage")],
    ["Linux package (.deb)", (n) => n.endsWith(".deb")],
  ];
  for (const [label, test] of need) {
    if (!names.some(test)) throw new Error(`missing required installer platform: ${label}`);
  }
}

async function selfTest() {
  const dir = await fsp.mkdtemp(path.join(os.tmpdir(), "kotoba-signer-test-"));
  try {
    const { privateKey, publicKey } = crypto.generateKeyPairSync("ed25519");
    const pem = privateKey.export({ type: "pkcs8", format: "pem" });
    const key = loadPrivateKey(pem);
    const pubHex = publicKeyHexFromPrivate(key);
    if (!/^[0-9a-f]{64}$/.test(pubHex)) throw new Error("derived public key is not 64 lowercase hex chars");
    const benign = path.join(dir, "Kotoba_9.9.9_x64-setup.exe");
    await fsp.writeFile(benign, Buffer.from("Kotoba benign signer self-test bytes\n"));
    const { manifest } = await signAssetFile(key, "9.9.9", benign);
    await verifyAssetFile(loadPublicKey(pubHex), "9.9.9", benign);
    const msg = canonicalMessage(manifest.version, manifest.asset_name, manifest.sha256);
    if (!verifyCanonical(publicKey, msg, Buffer.from(manifest.signature, "hex"))) {
      throw new Error("self-test: valid benign signature did not verify");
    }
    const tamperedHash = crypto.createHash("sha256").update(Buffer.from("tampered benign bytes\n")).digest("hex");
    if (verifyCanonical(publicKey, canonicalMessage(manifest.version, manifest.asset_name, tamperedHash), Buffer.from(manifest.signature, "hex"))) {
      throw new Error("self-test: tampered digest unexpectedly verified");
    }
    console.log(`self-test PASS (derived public key ${pubHex})`);
  } finally {
    await fsp.rm(dir, { recursive: true, force: true });
  }
}

async function main(argv) {
  const args = argv.slice(2);
  if (args.includes("--self-test")) {
    await selfTest();
    return;
  }
  let tag = "";
  let dir = "";
  let requireAll = false;
  let verifyOnly = false;
  let expectPublicKeyHex = null;
  const explicit = [];
  for (let i = 0; i < args.length; i++) {
    const a = args[i];
    if (a === "--tag" || a === "--version") tag = args[++i] ?? "";
    else if (a === "--dir") dir = args[++i] ?? "";
    else if (a === "--require-platforms") requireAll = true;
    else if (a === "--verify-only") verifyOnly = true;
    else if (a === "--expect-public-key-hex") expectPublicKeyHex = args[++i] ?? "";
    else if (a.startsWith("--")) throw new Error(`unknown argument: ${a}`);
    else explicit.push(a);
  }
  if (!tag) throw new Error("--tag vX.Y.Z (or --version X.Y.Z) is required");
  const version = normalizeVersion(tag);
  if (!dir && explicit.length === 0) throw new Error("--dir <directory> or explicit asset paths are required");
  const files = await collectFiles({ dir, explicit });
  if (files.length === 0) throw new Error("no installer assets found");
  if (requireAll) requirePlatforms(files);

  if (verifyOnly) {
    const publicKey = loadPublicKey(expectPublicKeyHex);
    for (const file of files) {
      await verifyAssetFile(publicKey, version, file);
      console.log(`verified ${path.basename(file)}`);
    }
    return;
  }

  const privateKey = loadPrivateKey(process.env.KOTOBA_UPDATE_SIGNING_KEY);
  const publicHex = publicKeyHexFromPrivate(privateKey);
  if (expectPublicKeyHex !== null) {
    const expected = expectPublicKeyHex.trim().toLowerCase();
    if (!/^[0-9a-f]{64}$/.test(expected) || /^0+$/.test(expected)) {
      throw new Error(
        "KOTOBA_UPDATE_PUBLIC_KEY_HEX variable is not provisioned as 64 hex chars (non-zero); refusing to sign a release the app cannot verify",
      );
    }
    if (expected !== publicHex) {
      throw new Error(
        "KOTOBA_UPDATE_PUBLIC_KEY_HEX does not match KOTOBA_UPDATE_SIGNING_KEY; provision the variable from the signer's derived public key before releasing",
      );
    }
  }

  for (const file of files) {
    const { manifest, sidecarPath } = await signAssetFile(privateKey, version, file);
    console.log(`signed ${manifest.asset_name} sha256=${manifest.sha256} -> ${path.basename(sidecarPath)}`);
  }
  // Printed so the release operator can confirm the GitHub *variable*
  // KOTOBA_UPDATE_PUBLIC_KEY_HEX matches this secret without exposing it.
  console.log(`derived KOTOBA_UPDATE_PUBLIC_KEY_HEX=${publicHex}`);
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  main(process.argv).catch((err) => {
    console.error(`::error::sign-update-assets: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  });
}
