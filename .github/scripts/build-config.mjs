#!/usr/bin/env node
// Prints the Tauri configuration that differs per version, for `tauri build
// --config`: a build number that rises from one release candidate to the next
// and to the release. Android refuses an APK with a lower one, and Apple allows
// only digits. Tauri's own number is the same for 0.2.0-rc.1 and 0.2.0.
//
//   node .github/scripts/build-config.mjs            # version from tauri.conf.json
//   node .github/scripts/build-config.mjs 0.2.0-rc.1
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

/** 0.2.0-rc.1 → 200001, 0.2.0-rc.2 → 200002, 0.2.0 → 200099, 0.2.1-rc.1 → 200101 */
export function buildNumber(version) {
  const m = /^(\d+)\.(\d+)\.(\d+)(?:-rc\.(\d+))?$/.exec(version);
  if (!m) throw new Error(`${version} is neither X.Y.Z nor X.Y.Z-rc.N`);
  const [major, minor, patch] = m.slice(1, 4).map(Number);
  const rc = m[4] === undefined ? 99 : Number(m[4]);
  // Android's limit is 2,100,000,000.
  if (major > 20 || minor > 999 || patch > 999 || (m[4] !== undefined && (rc < 1 || rc > 98))) throw new Error(`${version} has no build number`);
  return (major * 1_000_000 + minor * 1_000 + patch) * 100 + rc;
}

export function buildConfig(version) {
  const n = buildNumber(version);
  return { bundle: { android: { versionCode: n }, macOS: { bundleVersion: String(n) }, iOS: { bundleVersion: String(n) } } };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const conf = new URL("../../apps/desktop/src-tauri/tauri.conf.json", import.meta.url);
  console.log(JSON.stringify(buildConfig(process.argv[2] ?? JSON.parse(readFileSync(conf, "utf8")).version)));
}
