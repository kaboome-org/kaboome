import { expect, test } from "vitest";
import { versionLabel, versionUrl } from "./version";

test("a release shows its version and leads to its notes", () => {
  const v = { version: "0.3.0-rc.1", commit: "" };
  expect(versionLabel(v)).toBe("0.3.0-rc.1");
  expect(versionUrl(v)).toBe("https://github.com/kaboome-org/kaboome/releases/tag/v0.3.0-rc.1");
});

test("a nightly has the version of an older release, so it names its commit", () => {
  const v = { version: "0.2.0", commit: "1a2b3c4" };
  expect(versionLabel(v)).toBe("0.2.0 (1a2b3c4)");
  expect(versionUrl(v)).toBe("https://github.com/kaboome-org/kaboome/commit/1a2b3c4");
});
