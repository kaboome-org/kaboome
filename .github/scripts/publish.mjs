// Publishes the files of a build on GitHub (build.yml), so that nobody ever sees half a release:
// everything goes into a draft first, is compared with what is here, and then appears at once.
// GitHub's own errors (5xx) are tried again a few times. Running it again is safe.
//
//   publish.mjs nightly <tag> <commit> <title> <notes.md> <folder>   replaces the rolling pre-release
//   publish.mjs release <tag> <notes.md> <folder>                    a version tag; -rc.N is never "latest"
//   publish.mjs add <tag> <notes.md> <folder>                        more files for a published release
//   publish.mjs files <tag>                                          names of the files a release has
//
// Needs GH_TOKEN and GH_REPO, and no packages.
import { createHash } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import { basename, join } from "node:path";

const api = `${process.env.GITHUB_API_URL ?? "https://api.github.com"}/repos/${process.env.GH_REPO}`;
// Seconds between the attempts; a test makes them short.
const WAITS = (process.env.PUBLISH_WAITS ?? "5,15,30,60,60").split(",").map(Number);
const BOT = "github-actions[bot]";

const pause = (s) => new Promise((done) => setTimeout(done, s * 1000));

class Refused extends Error {
  constructor(what, response, text) {
    super(`${what}: HTTP ${response.status} ${text.slice(0, 300)}`);
    this.status = response.status;
    this.wait = Math.min(Number(response.headers.get("retry-after")) || 0, 120);
    // GitHub also says 403 when there were too many requests.
    const slower = response.headers.has("retry-after") || response.headers.get("x-ratelimit-remaining") === "0";
    this.passing = this.status >= 500 || this.status === 429 || (this.status === 403 && slower);
  }
}

async function once(method, url, body, type) {
  const what = `${method} ${new URL(url).pathname}`;
  const r = await fetch(url, {
    method,
    headers: {
      authorization: `Bearer ${process.env.GH_TOKEN}`,
      accept: "application/vnd.github+json",
      "x-github-api-version": "2022-11-28",
      ...(body && { "content-type": type ?? "application/json" }),
    },
    body: body && (type ? body : JSON.stringify(body)),
    signal: AbortSignal.timeout(type ? 600_000 : 60_000),
  });
  const text = await r.text();
  if (!r.ok) throw new Refused(what, r, text);
  return text ? JSON.parse(text) : null;
}

/** Tries again after an error of GitHub or the network, not after a real refusal (4xx). `before`
 *  clears away what the failed attempt may have left behind. */
async function again(attempt, { before, also = [] } = {}) {
  for (let n = 0; ; n++) {
    try {
      if (n > 0) await before?.();
      return await attempt();
    } catch (e) {
      const passing = !(e instanceof Refused) || e.passing || also.includes(e.status);
      if (!passing || n >= WAITS.length) throw e;
      const wait = Math.max(WAITS[n], e.wait ?? 0);
      console.log(`${e.message}; again in ${wait} s`);
      await pause(wait);
    }
  }
}

const get = (path) => again(() => once("GET", api + path));
const patch = (path, body, more) => again(() => once("PATCH", api + path, body), more);
const missing = (e) => {
  if (e instanceof Refused && e.status === 404) return null;
  throw e;
};
const remove = (path) => again(() => once("DELETE", api + path).catch(missing));

const published = (tag) => get(`/releases/tags/${tag}`).catch(missing);

async function pages(path) {
  const all = [];
  for (let page = 1; ; page++) {
    const some = await get(`${path}?per_page=100&page=${page}`);
    all.push(...some);
    if (some.length < 100) return all;
  }
}

/** Drafts an interrupted run left behind. Those of people are not touched. */
async function clearDrafts(tag) {
  for (const r of await pages("/releases")) {
    if (r.draft && r.tag_name === tag && r.author?.login === BOT) await remove(`/releases/${r.id}`);
  }
}

function filesIn(dir) {
  const files = readdirSync(dir)
    .sort()
    .map((name) => {
      const data = readFileSync(join(dir, name));
      return { name, data, digest: `sha256:${createHash("sha256").update(data).digest("hex")}` };
    });
  if (!files.length) throw new Error(`${dir} is empty, nothing to publish`);
  return files;
}

const assets = (release) => pages(`/releases/${release.id}/assets`);
const same = (asset, file) =>
  asset?.state === "uploaded" && asset.size === file.data.length && (!asset.digest || asset.digest === file.digest);

async function upload(release, file) {
  const url = `${release.upload_url.replace(/\{.*$/, "")}?name=${encodeURIComponent(file.name)}`;
  // A broken upload can leave an entry with this name.
  const before = async () => {
    for (const a of await assets(release)) if (a.name === file.name) await remove(`/releases/assets/${a.id}`);
  };
  await again(() => once("POST", url, file.data, "application/octet-stream"), { before });
  console.log(`uploaded ${file.name}`);
}

async function check(release, files) {
  const there = await assets(release);
  const bad = files.filter((f) => !same(there.find((a) => a.name === f.name), f)).map((f) => f.name);
  if (bad.length) throw new Error(`not complete at GitHub: ${bad.join(", ")}`);
}

/** A draft with all files, checked. Nobody but the maintainers sees it. */
async function draft(tag, fields, files) {
  await clearDrafts(tag);
  const body = { tag_name: tag, draft: true, ...fields };
  const release = await again(() => once("POST", `${api}/releases`, body), { before: () => clearDrafts(tag) });
  for (const f of files) await upload(release, f);
  await check(release, files);
  return release;
}

/** The draft appears. Whether it is the latest release is said each time: GitHub's default is yes. */
const publish = (release, fields, latest, more) =>
  patch(`/releases/${release.id}`, { ...fields, draft: false, make_latest: String(latest) }, more);

async function notLatest(tag) {
  const latest = await get("/releases/latest").catch(missing);
  if (latest?.tag_name === tag) throw new Error(`${tag} counts as the latest release, but must not`);
}

async function nightly(tag, sha, title, notes, dir) {
  const files = filesIn(dir);
  const fields = { name: title, body: readFileSync(notes, "utf8"), prerelease: true };
  // Under another name until the old one is gone: two releases cannot share a tag.
  const next = await draft(`${tag}-next`, { ...fields, target_commitish: sha }, files);
  // From here on only small steps. The tag comes first: if it is refused, the old one stays.
  await again(() => once("PATCH", `${api}/git/refs/tags/${tag}`, { sha, force: true }).catch((e) => {
    if (!(e instanceof Refused) || ![404, 422].includes(e.status)) throw e;
    return once("POST", `${api}/git/refs`, { ref: `refs/tags/${tag}`, sha });
  }));
  const old = await published(tag);
  if (old) await remove(`/releases/${old.id}`);
  // 422: GitHub may still know the old one for a moment.
  await publish(next, { ...fields, tag_name: tag }, false, { also: [422] });
  await notLatest(tag);
  console.log(`${tag} is ${title}`);
}

async function release(tag, notes, dir) {
  const files = filesIn(dir);
  const candidate = /-rc\.\d+$/.test(tag);
  const body = readFileSync(notes, "utf8");
  await get(`/git/ref/tags/${tag}`);
  const out = await published(tag);
  if (out) {
    // People and running apps have these files and their checksums already: they stay, also
    // if this build made other ones.
    const there = await assets(out);
    const lost = files.filter((f) => !there.some((a) => a.name === f.name && a.state === "uploaded"));
    if (lost.length) throw new Error(`${tag} is published without ${lost.map((f) => f.name).join(", ")}`);
    if (!files.every((f) => same(there.find((a) => a.name === f.name), f)))
      console.log(`::warning::${tag} is published already. Its files stay, those of this build are not used.`);
    await describe(out, body);
    return;
  }
  const fields = { name: tag, body, prerelease: candidate };
  const next = await draft(tag, fields, files);
  // Every full release becomes the latest. That would be wrong for a fix of an older line (1.0.1
  // after 2.0.0), which we do not have.
  await publish(next, { ...fields, tag_name: tag }, !candidate);
  if (candidate) await notLatest(tag);
  console.log(`${tag} is published`);
}

/** New notes. Which release is the latest stays as it is; GitHub would take this one by default. */
async function describe(release, body) {
  const latest = await get("/releases/latest").catch(missing);
  await patch(`/releases/${release.id}`, { body, make_latest: String(latest?.id === release.id) });
}

async function add(tag, notes, dir) {
  const files = filesIn(dir);
  const out = await published(tag);
  if (!out) throw new Error(`${tag} is not published`);
  const there = await assets(out);
  // All there: they stay. Only some of them, from an interrupted run: all anew, as a file
  // and its checksum belong together.
  if (!files.every((f) => there.some((a) => a.name === f.name && a.state === "uploaded"))) {
    for (const f of files) {
      for (const a of there) if (a.name === f.name) await remove(`/releases/assets/${a.id}`);
    }
    for (const f of files) await upload(out, f);
    await check(out, files).catch(async (e) => {
      // Not left there: the next run takes what is there for good.
      for (const a of await assets(out)) if (files.some((f) => f.name === a.name)) await remove(`/releases/assets/${a.id}`);
      throw e;
    });
  }
  await describe(out, readFileSync(notes, "utf8"));
}

async function files(tag) {
  const out = await published(tag);
  if (out) for (const a of await assets(out)) console.log(a.name);
}

const commands = { nightly: [nightly, 5], release: [release, 3], add: [add, 3], files: [files, 1] };
const [name, ...args] = process.argv.slice(2);
const [run, count] = commands[name] ?? [];
if (!run || args.length !== count || !process.env.GH_REPO) {
  console.error(`usage: ${basename(process.argv[1])} nightly|release|add|files …, see the top of the file`);
  process.exit(2);
}
try {
  await run(...args);
} catch (e) {
  console.error(`::error::${e.message}`);
  process.exit(1);
}
