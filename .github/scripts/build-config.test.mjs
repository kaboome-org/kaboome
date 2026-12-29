// node --test .github/scripts/build-config.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { buildConfig, buildNumber } from "./build-config.mjs";

test("build numbers rise in the order of the versions", () => {
  const order = ["0.1.0", "0.2.0-rc.1", "0.2.0-rc.2", "0.2.0-rc.10", "0.2.0", "0.2.1-rc.1", "0.2.1", "0.10.0", "1.0.0-rc.1", "1.0.0", "20.999.999"];
  const numbers = order.map(buildNumber);
  assert.deepEqual(numbers, [...numbers].sort((a, b) => a - b));
  assert.equal(new Set(numbers).size, order.length);
});

test("they are above Tauri's own numbers, which 0.1.0 was published with, and below Android's limit", () => {
  assert.ok(buildNumber("0.1.0") > 1000);
  assert.ok(buildNumber("20.999.999") <= 2_100_000_000);
});

test("anything else is refused rather than numbered wrongly", () => {
  for (const v of ["0.2", "v0.2.0", "0.2.0-beta.1", "0.2.0-rc", "0.2.0-rc.0", "0.2.0-rc.99", "0.1000.0", "21.0.0"]) assert.throws(() => buildNumber(v), v);
});

test("every platform with a number of its own gets it", () => {
  assert.deepEqual(buildConfig("0.2.0-rc.1"), { bundle: { android: { versionCode: 200001 }, macOS: { bundleVersion: "200001" }, iOS: { bundleVersion: "200001" } } });
});
