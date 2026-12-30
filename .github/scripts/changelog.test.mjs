import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { assemble, entries, release } from "./changelog.mjs";

const OLD = "## [0.1.0] - 2026-01-01\n\n- First. $& $1\n";
const URL = "https://example.org/compare/";

/** Runs `f` with a folder that has these entries. */
function folder(files, f, unreleased = "") {
  const root = mkdtempSync(join(tmpdir(), "changelog-"));
  try {
    mkdirSync(join(root, "changelog.d"));
    writeFileSync(join(root, "changelog.d/README.md"), "# How\n");
    for (const [name, text] of Object.entries(files)) writeFileSync(join(root, "changelog.d", name), text);
    writeFileSync(join(root, "CHANGELOG.md"), `# Changelog\n\n## [Unreleased]\n\n${unreleased}${OLD}\n[Unreleased]: ${URL}v0.1.0...HEAD\n[0.1.0]: x\n`);
    return f(root);
  } finally {
    rmSync(root, { recursive: true });
  }
}
const good = { "12.fixed.md": "- Two.\n  More $& of it. (#12)\n", "9.fixed.md": "- One. (#9)\n", "30-widget.added.md": "- New. (#30)\n", "3.security.md": "- Safe. (#3)\n" };

test("a release puts the entries together, in order, and removes the files", () => {
  folder(good, (root) => {
    assert.equal(release(root, "0.2.0", "2026-02-03"), 4);
    const text = readFileSync(join(root, "CHANGELOG.md"), "utf8");
    const section = "### Security\n\n- Safe. (#3)\n\n### Added\n\n- New. (#30)\n\n### Fixed\n\n- One. (#9)\n- Two.\n  More $& of it. (#12)\n";
    assert.equal(
      text,
      `# Changelog\n\n## [Unreleased]\n\n## [0.2.0] - 2026-02-03\n\n${section}\n${OLD}\n[Unreleased]: ${URL}v0.2.0...HEAD\n[0.2.0]: ${URL}v0.1.0...v0.2.0\n[0.1.0]: x\n`,
    );
    assert.deepEqual(readdirSync(join(root, "changelog.d")), ["README.md"]);
    assert.throws(() => release(root, "0.2.1", "2026-02-04"), /no entries/);
  });
});

test("a release after a candidate is compared with the last release, not with the candidate", () => {
  folder(good, (root) => {
    release(root, "0.2.0-rc.1", "2026-02-03");
    writeFileSync(join(root, "changelog.d/40.fixed.md"), "- Late. (#40)\n");
    release(root, "0.2.0-rc.2", "2026-02-04");
    writeFileSync(join(root, "changelog.d/41.fixed.md"), "- Later. (#41)\n");
    release(root, "0.2.0", "2026-02-05");
    const links = readFileSync(join(root, "CHANGELOG.md"), "utf8").match(/^\[.*\]: .*$/gm);
    assert.deepEqual(links, [
      `[Unreleased]: ${URL}v0.2.0...HEAD`,
      `[0.2.0]: ${URL}v0.1.0...v0.2.0`,
      `[0.2.0-rc.2]: ${URL}v0.2.0-rc.1...v0.2.0-rc.2`,
      `[0.2.0-rc.1]: ${URL}v0.1.0...v0.2.0-rc.1`,
      "[0.1.0]: x",
    ]);
  });
});

test("nothing is written if anything is wrong", () => {
  for (const [files, version, date] of [
    [{ ...good, "x.fixed.md": "- No number. (#1)" }, "0.2.0", "2026-02-03"],
    [good, "0.1.0", "2026-02-03"],
    [good, "0.2", "2026-02-03"],
    [good, "0.2.0", "today"],
  ]) {
    folder(files, (root) => {
      const before = readFileSync(join(root, "CHANGELOG.md"), "utf8");
      assert.throws(() => release(root, version, date));
      assert.equal(readFileSync(join(root, "CHANGELOG.md"), "utf8"), before);
      assert.equal(readdirSync(join(root, "changelog.d")).length, Object.keys(files).length + 1);
    });
  }
});

test("wrong names and forms are named", () => {
  for (const [name, text] of [
    ["fix.md", "- A. (#1)"],
    ["1.bugfix.md", "- A. (#1)"],
    ["1.fixed.md", "A. (#1)"],
    ["1.fixed.md", "- A.\nmore (#1)"],
    ["1.fixed.md", "- A.\n\n  more (#1)"],
    ["1.fixed.md", "- A. (#2)"],
    ["22.fixed.md", "- A. (#223)"],
    ["5.constructor.md", "- A. (#5)"],
    ["1.fixed.md", `- ${"a".repeat(120)} (#1)`],
    ["1.fixed.md", ""],
  ]) {
    folder({ [name]: text }, (root) => assert.ok(entries(root).problems[0]?.includes(name), `${name}: ${text}`));
  }
  folder(good, (root) => assert.deepEqual(entries(root).problems, []));
  folder({}, (root) => assert.match(entries(root).problems[0], /under "Unreleased"/), "### Fixed\n\n- Old way. (#5)\n\n");
  assert.equal(assemble([]), "");
});

test("the entries in this repository are fine", () => {
  assert.deepEqual(entries(join(dirname(fileURLToPath(import.meta.url)), "../..")).problems, []);
});
