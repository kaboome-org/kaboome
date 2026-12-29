import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { iosState } from "./ios-missing.mjs";

const other = { name: "android", conclusion: "success", steps: [{}] };
const ios = (conclusion, steps, runner_id = 0) => [other, { name: "ios", conclusion, steps, runner_id }];

test("built, or never got a runner", () => {
  assert.equal(iosState(ios("success", [{}, {}])), "built");
  // As GitHub reported it for v0.2.0-rc.1, attempt 1.
  assert.equal(iosState(ios("cancelled", [])), "missing");
  assert.equal(iosState(ios("failure", [])), "missing");
  assert.equal(iosState([other, { name: "ios", conclusion: "cancelled" }]), "missing");
});

test("a build that ran and went wrong stops the release", () => {
  assert.equal(iosState(ios("failure", [{}])), "broken");
  assert.equal(iosState(ios("cancelled", [{}])), "broken");
  assert.equal(iosState(ios("cancelled", [], 7)), "broken");
  assert.equal(iosState(ios(null, [])), "broken");
  assert.equal(iosState(ios("skipped", [])), "broken");
  assert.equal(iosState([other]), "unknown");
});

test("the script prints the state and fails when it must", () => {
  const file = fileURLToPath(new URL("ios-missing.mjs", import.meta.url));
  const input = (jobs) => ({ input: JSON.stringify({ jobs }), encoding: "utf8" });
  assert.equal(execFileSync("node", [file], input(ios("cancelled", []))), "missing\n");
  const broken = spawnSync("node", [file], input(ios("failure", [{}])));
  assert.equal(broken.status, 1);
});
