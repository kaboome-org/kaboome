import { expect, test } from "vitest";
import { i18n } from "./i18n/index.svelte";
import { gigabytes } from "./size";

test("sizes in the language of the app", () => {
  i18n.set("en");
  expect(gigabytes(2_481_831_936)).toBe("2.5");
  expect(gigabytes(0)).toBe("0.0");
  i18n.set("de");
  expect(gigabytes(2_481_831_936)).toBe("2,5");
  i18n.set("en");
});
