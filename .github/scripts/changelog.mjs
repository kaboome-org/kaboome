#!/usr/bin/env node
// The changelog entries in changelog.d/ (one file each, see its README).
//
//   node .github/scripts/changelog.mjs check                    # names and form; run by CI
//   node .github/scripts/changelog.mjs preview                  # as they will look
//   node .github/scripts/changelog.mjs release 0.4.0 [date]     # into CHANGELOG.md, and removes the files
import { existsSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SECTIONS = { security: "Security", added: "Added", changed: "Changed", fixed: "Fixed" };
const NAME = /^(\d+)(?:-[a-z0-9-]+)?\.([a-z]+)\.md$/;
const UNRELEASED = "## [Unreleased]\n";

/** The entries below `root`, by section and number, and what is wrong with them. */
export function entries(root) {
  const dir = join(root, "changelog.d");
  const found = [];
  const problems = [];
  for (const file of existsSync(dir) ? readdirSync(dir).sort() : []) {
    if (file === "README.md") continue;
    const wrong = (what) => problems.push(`changelog.d/${file}: ${what}`);
    const [, number, section] = NAME.exec(file) ?? [];
    if (!number || !Object.hasOwn(SECTIONS, section)) {
      wrong(`the name must be <number>.<section>.md, with ${Object.keys(SECTIONS).join(", ")}`);
      continue;
    }
    const text = readFileSync(join(dir, file), "utf8").replaceAll("\r\n", "\n").trimEnd();
    const lines = text.split("\n");
    if (!lines[0].startsWith("- ")) wrong('must start with "- "');
    if (lines.some((l, i) => i > 0 && !/^(- | {2,}\S)/.test(l))) wrong("further lines are indented by two spaces, without empty ones");
    if (lines.some((l) => l.length > 120)) wrong("has a line of more than 120 characters");
    if (!new RegExp(`#${number}(?!\\d)`).test(text)) wrong(`does not name #${number}`);
    found.push({ file, number: Number(number), section, text });
  }
  // A change in the wrong place would get into the release without anybody noticing.
  const [, rest] = readFileSync(join(root, "CHANGELOG.md"), "utf8").split(UNRELEASED);
  if (rest === undefined) problems.push('CHANGELOG.md: has no "## [Unreleased]"');
  else if (rest.split(/^## /m)[0].trim()) problems.push('CHANGELOG.md: entries go into a file of their own in changelog.d/, not under "Unreleased"');
  const order = Object.keys(SECTIONS);
  found.sort((a, b) => order.indexOf(a.section) - order.indexOf(b.section) || a.number - b.number || a.file.localeCompare(b.file));
  return { found, problems };
}

/** The entries as the sections of a release. */
export function assemble(found) {
  return Object.entries(SECTIONS)
    .map(([id, title]) => [title, found.filter((e) => e.section === id).map((e) => e.text)])
    .filter(([, texts]) => texts.length)
    .map(([title, texts]) => `### ${title}\n\n${texts.join("\n")}\n`)
    .join("\n");
}

/** Puts the entries into CHANGELOG.md as `version` and removes their files. */
export function release(root, version, date) {
  if (!/^\d+\.\d+\.\d+(-rc\.\d+)?$/.test(version)) throw new Error(`${version} is not a version (X.Y.Z or X.Y.Z-rc.N)`);
  if (!/^\d{4}-\d{2}-\d{2}$/.test(date)) throw new Error(`${date} is not a date (YYYY-MM-DD)`);
  const { found, problems } = entries(root);
  if (problems.length) throw new Error(problems.join("\n"));
  if (!found.length) throw new Error("changelog.d/ has no entries");
  const file = join(root, "CHANGELOG.md");
  const old = readFileSync(file, "utf8");
  if (old.includes(`## [${version}]`)) throw new Error(`CHANGELOG.md already has a section ${version}`);
  const link = /^\[Unreleased\]: (.*\/compare\/)(v[^.]+\.[^\n]*?)\.\.\.HEAD$/m;
  if (!link.test(old)) throw new Error('CHANGELOG.md: the link "[Unreleased]: …/compare/v…...HEAD" is missing');
  // A release is compared with the last release, a candidate also with the one before it.
  const last = version.includes("-") ? link.exec(old)[2] : `v${/^## \[(\d+\.\d+\.\d+)\]/m.exec(old)?.[1] ?? link.exec(old)[2].slice(1)}`;
  writeFileSync(
    file,
    old
      .replace(UNRELEASED, () => `${UNRELEASED}\n## [${version}] - ${date}\n\n${assemble(found)}`)
      .replace(link, (_, url) => `[Unreleased]: ${url}v${version}...HEAD\n[${version}]: ${url}${last}...v${version}`),
  );
  for (const e of found) rmSync(join(root, "changelog.d", e.file));
  return found.length;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = join(fileURLToPath(import.meta.url), "../../..");
  const [command, version, date] = process.argv.slice(2);
  try {
    const { found, problems } = entries(root);
    if (command === "check") {
      if (problems.length) throw new Error(problems.join("\n"));
      console.log(`${found.length} entries, all fine`);
    } else if (command === "preview") {
      for (const p of problems) console.error(p);
      console.log(assemble(found) || "no entries");
    } else if (command === "release" && version) {
      const n = release(root, version, date ?? new Date().toISOString().slice(0, 10));
      console.log(`${n} entries moved to CHANGELOG.md as ${version}. Add an introduction, and look at the order.`);
    } else throw new Error("usage: changelog.mjs check | preview | release X.Y.Z [YYYY-MM-DD]");
  } catch (e) {
    console.error(e.message);
    process.exit(1);
  }
}
