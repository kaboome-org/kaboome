import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "../..");
const version = JSON.parse(readFileSync(join(root, "apps/desktop/package.json"), "utf8")).version;

/** The script's result for a CHANGELOG.md with this heading and text, next to the real manifests. */
function notes(heading, text, ...args) {
  return withFiles([], heading, text, ...args);
}

function withFiles(entries, heading, text, ...args) {
  const dir = mkdtempSync(join(tmpdir(), "release-notes-"));
  try {
    const files = execFileSync("git", ["ls-files", "Cargo.lock", "*Cargo.toml", "apps/desktop/package*.json", "*tauri.conf.json", ".github/scripts/release-notes.sh"], { cwd: root, encoding: "utf8" });
    for (const f of files.trim().split("\n")) cpSync(join(root, f), join(dir, f), { recursive: true });
    writeFileSync(join(dir, "CHANGELOG.md"), `# Changelog\n\n${heading}\n\n${text}\n\n## [0.0.1] - 2020-01-01\n\nPENDING there\n`);
    mkdirSync(join(dir, "changelog.d"));
    for (const f of ["README.md", ...entries]) writeFileSync(join(dir, "changelog.d", f), "- X (#1)\n");
    return spawnSync("bash", [join(dir, ".github/scripts/release-notes.sh"), `v${version}`, ...args], { encoding: "utf8" });
  } finally {
    rmSync(dir, { recursive: true });
  }
}

test("the section of the version, a remark, and how it was made", () => {
  const made = "Generated-with: Open AgentHub (https://open-agenthub.github.io)";
  assert.equal(notes(`## [${version}] - 2026-01-02`, "- News").stdout.trim(), `- News\n\n${made}`);
  assert.equal(notes(`## [${version}] - 2026-01-02`, "- News", "> Later").stdout.trim(), `- News\n\n> Later\n\n${made}`);
});

test("no entry is left behind in changelog.d", () => {
  const r = withFiles(["1.fixed.md"], `## [${version}] - 2026-01-02`, "- News");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /1\.fixed\.md/);
});

test("nothing unfinished is published", () => {
  for (const [heading, text] of [
    [`## [${version}] - DATE`, "- News"],
    [`## [${version}]`, "- News"],
    [`## [${version}] - 2026-01-02`, "- PENDING: more news"],
    [`## [${version}] - 2026-01-02`, ""],
    ["## [9.9.9] - 2026-01-02", "- News"],
  ]) {
    const r = notes(heading, text);
    assert.equal(r.status, 1, heading);
    assert.equal(r.stdout, "");
  }
});
