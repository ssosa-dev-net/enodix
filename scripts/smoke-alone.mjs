// Runs every area of the end-to-end smoke test by itself (#499), one after
// the other, each with an app, servers and folders of its own, and goes on
// after one that fails. It shows an area that relies on another it does not
// name (`needs` in scripts/smoke/areas.mjs). CI runs it every night.
//
//   npm run app:build && npm run smoke:alone [-- <area> ...]
//
// The variables of scripts/smoke.mjs apply; the pictures and the network log
// of each area go in a folder of its own below the ones named there.

import { spawnSync } from "node:child_process";
import { join } from "node:path";

import { AREAS } from "./smoke/areas.mjs";
import { planned } from "./smoke/plan.mjs";

/** Far more than an area takes with those it needs (about two minutes). */
const LIMIT_MS = 10 * 60_000;

const asked = process.argv.slice(2);
if (asked.length > 0) planned(AREAS, { only: asked.join(",") });
const names = AREAS.map((area) => area.name).filter(
  (name) => asked.length === 0 || asked.includes(name),
);

const failed = [];
for (const name of names) {
  console.log(`\n=== ${name}`);
  const env = { ...process.env, SMOKE_ONLY: name };
  delete env.SMOKE_GROUP;
  for (const folder of ["SMOKE_SCREENSHOTS", "SMOKE_NET_LOGS"]) {
    if (env[folder]) env[folder] = join(env[folder], name);
  }
  const started = Date.now();
  const { status } = spawnSync(process.execPath, ["scripts/smoke.mjs"], {
    env,
    stdio: "inherit",
    timeout: LIMIT_MS,
  });
  const seconds = Math.round((Date.now() - started) / 1000);
  console.log(
    `=== ${name} ${status === 0 ? "passed" : "FAILED"}, ${seconds} s`,
  );
  if (status !== 0) failed.push(name);
}
console.log(
  `\n${names.length - failed.length} of ${names.length} areas passed alone`,
);
if (failed.length > 0) {
  console.error(`failed: ${failed.join(", ")}`);
  process.exit(1);
}
