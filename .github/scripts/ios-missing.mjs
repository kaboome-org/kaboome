// Whether a release may go out although its iOS build did not succeed.
//
// `needs.ios.result` cannot tell: an iOS job that never got a macOS runner is
// shown as "cancelled", but counts as failed, like one that broke. The jobs of
// the run can: without a runner not a single step ran,
// and none is named (`runner_id` is 0).
//
//   gh api …/attempts/<n>/jobs | node ios-missing.mjs
//
// Prints "built" or "missing". Exits with 1 if the build itself went wrong.

/** @param {{ name: string, conclusion: string | null, steps?: unknown[], runner_id?: number | null }[]} jobs */
export function iosState(jobs) {
  const ios = jobs.filter((j) => j.name === "ios");
  if (ios.length !== 1) return "unknown";
  const [{ conclusion, steps = [], runner_id }] = ios;
  if (conclusion === "success") return "built";
  if (steps.length === 0 && !runner_id && (conclusion === "cancelled" || conclusion === "failure")) return "missing";
  return "broken";
}

if (import.meta.main ?? process.argv[1]?.endsWith("ios-missing.mjs")) {
  let text = "";
  for await (const chunk of process.stdin) text += chunk;
  const state = iosState(JSON.parse(text).jobs);
  if (state === "built" || state === "missing") console.log(state);
  else {
    console.error(`The iOS build is ${state}: see its log. Nothing is published.`);
    process.exitCode = 1;
  }
}
