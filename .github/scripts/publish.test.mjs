// The real script against a small GitHub of its own, which fails where a test says so.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("./publish.mjs", import.meta.url));
const digest = (data) => `sha256:${createHash("sha256").update(data).digest("hex")}`;

class GitHub {
  releases = [];
  tags = {};
  latest = null;
  log = [];
  /** `(method, path) => "before" | "after" | status`: fail before or after the work is done. */
  fails = () => null;
  /** Called after every request. */
  look = () => {};
  id = 100;

  add(tag, files, more = {}) {
    const gh = this;
    const id = ++this.id;
    const upload = { get upload_url() { return `${gh.base}/repos/o/r/releases/${id}/assets{?name,label}`; } };
    const r = { id, tag_name: tag, draft: false, prerelease: false, body: "old", author: { login: "github-actions[bot]" }, assets: [], ...more };
    Object.defineProperties(r, Object.getOwnPropertyDescriptors(upload));
    for (const [name, text] of Object.entries(files)) r.assets.push({ id: ++this.id, name, state: "uploaded", size: text.length, digest: digest(text) });
    this.releases.push(r);
    this.tags[tag] ??= "old";
    if (!r.draft && !r.prerelease) this.latest = r.id;
    return r;
  }
  out(tag) {
    return this.releases.find((r) => r.tag_name === tag && !r.draft);
  }
  names(tag) {
    return this.out(tag)?.assets.map((a) => a.name).sort();
  }

  handle(method, url, body) {
    const path = url.pathname.replace("/repos/o/r", "");
    const id = Number(path.match(/^\/releases\/(?:assets\/)?(\d+)/)?.[1]);
    const r = this.releases.find((x) => x.id === id);
    const page = (list) => [200, list.slice((url.searchParams.get("page") - 1) * 100, url.searchParams.get("page") * 100)];
    const json = () => JSON.parse(body);
    const change = (rel, f) => {
      if (f.draft === false && this.releases.some((x) => x !== rel && !x.draft && x.tag_name === f.tag_name)) return [422, "already_exists"];
      if (f.make_latest === "true" && (f.draft || f.prerelease)) return [422, "cannot be latest"];
      const { make_latest = "true", ...rest } = f;
      Object.assign(rel, rest);
      if (!rel.draft && !rel.prerelease && make_latest === "true") this.latest = rel.id;
      if (!rel.draft) this.tags[rel.tag_name] ??= rel.target_commitish;
      return [200, rel];
    };
    if (method === "GET" && path === "/releases") return page(this.releases);
    if (method === "GET" && path === "/releases/latest") return this.latest ? [200, this.releases.find((x) => x.id === this.latest)] : [404, ""];
    if (method === "GET" && path.startsWith("/releases/tags/")) return this.out(path.slice(15)) ? [200, this.out(path.slice(15))] : [404, ""];
    if (method === "GET" && path.startsWith("/git/ref/tags/")) return this.tags[path.slice(14)] ? [200, {}] : [404, ""];
    if (method === "GET" && path.endsWith("/assets")) return page(r.assets);
    if (method === "PATCH" && path.startsWith("/git/refs/tags/")) {
      const tag = path.slice(15);
      if (!this.tags[tag]) return [422, "Reference does not exist"];
      this.tags[tag] = json().sha;
      return [200, {}];
    }
    if (method === "POST" && path === "/git/refs") return (this.tags[json().ref.slice(10)] = json().sha), [201, {}];
    if (method === "POST" && path === "/releases") {
      const { draft, ...rest } = json();
      const rel = this.add("", {}, { draft: true });
      return change(rel, { ...rest, draft });
    }
    if (method === "POST" && path.endsWith("/assets")) {
      const name = url.searchParams.get("name");
      if (r.assets.some((a) => a.name === name)) return [422, "already_exists"];
      r.assets.push({ id: ++this.id, name, state: "uploaded", size: body.length, digest: digest(body) });
      return [201, {}];
    }
    if (method === "PATCH" && r) return change(r, json());
    if (method === "DELETE" && path.startsWith("/releases/assets/")) {
      for (const x of this.releases) x.assets = x.assets.filter((a) => a.id !== id);
      return [204, ""];
    }
    if (method === "DELETE" && r) return (this.releases = this.releases.filter((x) => x !== r)), [204, ""];
    return [404, `unexpected ${method} ${path}`];
  }

  async serve(work) {
    const server = createServer((req, res) => {
      const parts = [];
      req.on("data", (d) => parts.push(d));
      req.on("end", () => {
        const url = new URL(req.url, this.base);
        this.log.push(`${req.method} ${url.pathname.replace("/repos/o/r", "")}`);
        const fail = this.fails(req.method, url.pathname.replace("/repos/o/r", ""), Buffer.concat(parts).toString());
        let answer = fail === "before" ? [500, "oops"] : typeof fail === "number" ? [fail, "no"] : fail?.status ? [fail.status, "slow down", fail.headers] : this.handle(req.method, url, Buffer.concat(parts));
        if (fail === "after") answer = [500, "oops"];
        this.look();
        const [status, data, headers] = answer;
        res.writeHead(status, headers).end(status === 204 ? undefined : typeof data === "string" ? data : JSON.stringify(data));
      });
    });
    await new Promise((done) => server.listen(0, "127.0.0.1", done));
    this.base = `http://127.0.0.1:${server.address().port}`;
    try {
      return await work();
    } finally {
      server.close();
    }
  }
}

/** Runs the script with these files in the folder; `rest` are the arguments before notes and folder. */
async function run(gh, rest, files, waits = "0,0,0") {
  const root = mkdtempSync(join(tmpdir(), "publish-"));
  try {
    mkdirSync(join(root, "assets"));
    writeFileSync(join(root, "notes.md"), "new notes");
    for (const [name, text] of Object.entries(files ?? {})) writeFileSync(join(root, "assets", name), text);
    const args = files ? [...rest, join(root, "notes.md"), join(root, "assets")] : rest;
    return await gh.serve(
      () =>
        new Promise((done) => {
          const env = { ...process.env, GITHUB_API_URL: gh.base, GH_REPO: "o/r", GH_TOKEN: "secret", PUBLISH_WAITS: waits };
          const p = spawn(process.execPath, [SCRIPT, ...args], { env });
          let out = "";
          for (const s of [p.stdout, p.stderr]) s.on("data", (d) => (out += d));
          p.on("close", (code) => done({ code, out }));
        }),
    );
  } finally {
    rmSync(root, { recursive: true });
  }
}

const NEW = { "a.apk": "new a", "b.deb": "new b", "c.exe": "new c" };
const nightly = ["nightly", "nightly", "sha2", "Nightly (sha2)"];
/** Fails the first `times` requests that match. */
const first = (times, how, match) => (...request) => (match(...request) && times-- > 0 ? how : null);

function withNightly() {
  const gh = new GitHub();
  gh.add("v1.0.0", { "a.apk": "one" });
  gh.add("nightly", { "a.apk": "old a", "b.deb": "old b" }, { prerelease: true });
  return gh;
}
function assertNew(gh) {
  assert.deepEqual(gh.names("nightly"), Object.keys(NEW));
  assert.equal(gh.tags.nightly, "sha2");
  const r = gh.out("nightly");
  assert.deepEqual([r.name, r.body, r.prerelease], ["Nightly (sha2)", "new notes", true]);
  assert.equal(gh.releases.length, 2, "nothing is left behind");
  assert.equal(gh.releases.find((x) => x.id === gh.latest).tag_name, "v1.0.0");
}

test("the nightly is replaced, and is complete whenever it can be seen", async () => {
  const gh = withNightly();
  let without = 0;
  gh.look = () => {
    const names = gh.names("nightly");
    if (!names) without++;
    else assert.ok(names.length === 3 || names.join() === "a.apk,b.deb");
  };
  const r = await run(gh, nightly, NEW);
  assert.equal(r.code, 0, r.out);
  assertNew(gh);
  assert.equal(without, 1, "gone only between the last two steps");
});

test("the very first nightly works, too", async () => {
  const gh = withNightly();
  gh.releases.pop();
  delete gh.tags.nightly;
  assert.equal((await run(gh, nightly, NEW)).code, 0);
  assertNew(gh);
});

test("an error of GitHub is tried again, at every step and whether or not the step was done", async () => {
  const steps = new Set();
  const gh = withNightly();
  await run(gh, nightly, NEW);
  for (const l of gh.log) steps.add(l.replace(/\d+/g, "N"));
  assert.ok(steps.size >= 9, [...steps].join("\n"));
  for (const step of steps) {
    for (const how of ["before", "after"]) {
      const gh = withNightly();
      gh.fails = first(2, how, (m, p) => `${m} ${p}`.replace(/\d+/g, "N") === step);
      const r = await run(gh, nightly, NEW);
      assert.equal(r.code, 0, `${step}, ${how}: ${r.out}`);
      assertNew(gh);
    }
  }
});

test("if GitHub stays broken, the old nightly stays", async () => {
  for (const step of [/^POST .*\/assets$/, /^POST \/releases$/, /^PATCH \/git/]) {
    const gh = withNightly();
    gh.fails = (m, p) => (step.test(`${m} ${p}`) ? "before" : null);
    const r = await run(gh, nightly, NEW);
    assert.equal(r.code, 1);
    assert.match(r.out, /::error::.*HTTP 500/);
    assert.deepEqual(gh.names("nightly"), ["a.apk", "b.deb"]);
    // The next run cleans up and succeeds.
    gh.fails = () => null;
    assert.equal((await run(gh, nightly, NEW)).code, 0);
    assertNew(gh);
  }
});

test("a run after one that broke off at the last step publishes the nightly", async () => {
  const gh = withNightly();
  gh.fails = (m, p, body) => (m === "PATCH" && body.includes('"draft":false') ? "before" : null);
  assert.equal((await run(gh, nightly, NEW)).code, 1);
  assert.equal(gh.names("nightly"), undefined);
  gh.fails = () => null;
  assert.equal((await run(gh, nightly, NEW)).code, 0);
  assertNew(gh);
});

test("a refusal is not tried again, and the token is not shown", async () => {
  const gh = withNightly();
  gh.fails = (m, p) => (m === "PATCH" && p.startsWith("/git") ? 403 : null);
  const r = await run(gh, nightly, NEW);
  assert.equal(r.code, 1);
  assert.equal(gh.log.filter((l) => l.startsWith("PATCH /git")).length, 1);
  assert.deepEqual(gh.names("nightly"), ["a.apk", "b.deb"]);
  assert.ok(!r.out.includes("secret"));
});

test("a 403 that only means too many requests is tried again", async () => {
  for (const headers of [{ "retry-after": "0" }, { "x-ratelimit-remaining": "0" }]) {
    const gh = withNightly();
    gh.fails = first(2, { status: 403, headers }, (m, p) => m === "POST" && p === "/releases");
    const r = await run(gh, nightly, NEW);
    assert.equal(r.code, 0, r.out);
    assertNew(gh);
  }
});

test("nothing built replaces nothing", async () => {
  const gh = withNightly();
  assert.equal((await run(gh, nightly, {})).code, 1);
  assert.deepEqual(gh.log, []);
});

test("a release appears complete, and only a full one is the latest", async () => {
  for (const [tag, latest] of [["v1.1.0", "v1.1.0"], ["v1.1.0-rc.1", "v1.0.0"]]) {
    const gh = withNightly();
    gh.tags[tag] = "sha3";
    gh.look = () => assert.ok([undefined, 3].includes(gh.names(tag)?.length));
    gh.fails = first(2, "after", (m, p, body) => m === "PATCH" && body.includes('"draft":false'));
    const r = await run(gh, ["release", tag], NEW);
    assert.equal(r.code, 0, r.out);
    assert.equal(gh.out(tag).prerelease, tag.includes("rc"));
    assert.equal(gh.releases.find((x) => x.id === gh.latest).tag_name, latest);
    assert.deepEqual(gh.names("nightly"), ["a.apk", "b.deb"]);
  }
});

test("a release that breaks off is never seen, and the next run publishes it", async () => {
  const gh = withNightly();
  gh.tags["v1.1.0"] = "sha3";
  gh.fails = (m, p, body) => (m === "POST" && body === "new c" ? "after" : null);
  assert.equal((await run(gh, ["release", "v1.1.0"], NEW)).code, 1);
  assert.equal(gh.out("v1.1.0"), undefined);
  gh.fails = () => null;
  assert.equal((await run(gh, ["release", "v1.1.0"], NEW)).code, 0);
  assert.deepEqual(gh.names("v1.1.0"), Object.keys(NEW));
  assert.equal(gh.releases.length, 3);
});

test("running a release again changes no file that is out, nor which one is the latest", async () => {
  const gh = withNightly();
  const [newer] = [gh.add("v1.1.0", NEW), gh.add("v1.2.0", NEW)].slice(1);
  const before = structuredClone(gh.out("v1.1.0").assets);
  const r = await run(gh, ["release", "v1.1.0"], { ...NEW, "a.apk": "built again" });
  assert.equal(r.code, 0, r.out);
  assert.match(r.out, /::warning::v1\.1\.0 is published already/);
  assert.deepEqual(gh.out("v1.1.0").assets, before);
  assert.equal(gh.out("v1.1.0").body, "new notes");
  assert.equal(gh.latest, newer.id);
  // A file that is missing there is an error, not something to mix in.
  assert.equal((await run(gh, ["release", "v1.1.0"], { ...NEW, "d.rpm": "d" })).code, 1);
});

test("a release needs its tag, and a draft of a person stays", async () => {
  const gh = withNightly();
  assert.equal((await run(gh, ["release", "v1.1.0"], NEW)).code, 1);
  gh.tags["v1.1.0"] = "sha3";
  const mine = gh.add("v1.1.0", {}, { draft: true, author: { login: "someone" } });
  assert.equal((await run(gh, ["release", "v1.1.0"], NEW)).code, 0);
  assert.ok(gh.releases.includes(mine));
});

test("the iOS build is added once, with its checksum", async () => {
  const gh = withNightly();
  gh.add("v1.1.0", NEW);
  const ios = { "x.ipa": "ipa", "x.ipa.sha256": "sum" };
  // The first try breaks off between the two files.
  gh.fails = (m, p, body) => (m === "POST" && body === "sum" ? "before" : null);
  assert.equal((await run(gh, ["add", "v1.1.0"], ios)).code, 1);
  gh.fails = () => null;
  const again = { "x.ipa": "ipa 2", "x.ipa.sha256": "sum 2" };
  assert.equal((await run(gh, ["add", "v1.1.0"], again)).code, 0);
  const of = (name) => gh.out("v1.1.0").assets.find((a) => a.name === name).digest;
  assert.deepEqual([of("x.ipa"), of("x.ipa.sha256")], [digest("ipa 2"), digest("sum 2")], "they belong together");
  assert.equal((await run(gh, ["add", "v1.1.0"], ios)).code, 0);
  assert.equal(of("x.ipa"), digest("ipa 2"), "what is out stays");
  assert.equal(gh.names("v1.1.0").length, 5);
  // One that arrived damaged does not stay, so that a repeat brings it in order.
  gh.out("v1.1.0").assets.splice(3);
  gh.look = () => gh.out("v1.1.0").assets.filter((a) => a.name === "x.ipa").forEach((a) => (a.digest = digest("broken")));
  assert.equal((await run(gh, ["add", "v1.1.0"], ios)).code, 1);
  gh.look = () => {};
  assert.equal((await run(gh, ["add", "v1.1.0"], ios)).code, 0);
  assert.equal(of("x.ipa"), digest("ipa"));
  const r = await run(gh, ["files", "v1.1.0"]);
  assert.ok(r.out.split("\n").includes("x.ipa"));
  assert.deepEqual(await run(gh, ["files", "v9.9.9"]), { code: 0, out: "" });
});
