// End-to-end smoke test: launches the built app and the test SSH server,
// drives the real interface through the WebView2 DevTools protocol, and
// checks what a user would see.
//
//   npm run app:build && npm run smoke
//
// Windows only for now: it relies on WebView2's remote-debugging switch.
//
// It is a row of areas (scripts/smoke/areas.mjs has the table, the files
// beside it the areas and what they share). None of these set, all of them
// run in one row, each from what the areas before it left:
//
//   SMOKE_ONLY=<area>[,<area>]  only these areas, after the ones they need,
//                      from the state each starts from (#499)
//   SMOKE_GROUP=<group>  only the areas of one of CI's groups
//
// `npm run smoke:alone` runs every area by itself, one after the other, and
// goes on after one that fails (scripts/smoke-alone.mjs).
//
// Where it finds what it runs, for a computer with no Rust toolchain
// (`npm run smoke:sandbox`, scripts/sandbox.mjs, #139); none set, it builds
// and runs everything from this checkout as always:
//
//   SMOKE_APP_FOLDER   the folder of enodix.exe, enodix-cli.exe and
//                      python\ (default target/release); written to (the
//                      installed and portable markers)
//   SMOKE_TEST_SERVER  a test_ssh_server.exe built beforehand: run as it
//                      is, with no cargo build (default: built here)
//   SMOKE_PYTHON       the Python the test itself asks first (the app looks
//                      for one on its own, through py -3, python3, python)
//   SMOKE_WEBVIEW2_POLICY  set: WebView2's arguments also go in the
//                      machine's WebView2 policy (`webviewPolicy`; an
//                      elevated app ignores the environment variable)
//
// To repeat one step quickly (#141):
//
//   SMOKE_SPLIT_TYPING_REPEAT=<n>  severalInAWindow's typing in each of two
//                      panes done n times over (default once)

import { rmSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

import { AREAS } from "./smoke/areas.mjs";
import {
  INSTALLED_MARKER,
  PORTABLE_MARKER,
  captureFailure,
  children,
  connections,
  contrastFailures,
  fail,
  noConnectionOfItsOwn,
  releaseServer,
  userData,
} from "./smoke/helpers.mjs";
import { planned } from "./smoke/plan.mjs";
import { reach, shownSession, startRun, stateIndex } from "./smoke/start.mjs";

const only = process.env.SMOKE_ONLY || null;
const group = process.env.SMOKE_GROUP || null;
let areas;
try {
  areas = planned(AREAS, { only, group });
} catch (error) {
  console.error(`SMOKE_ONLY or SMOKE_GROUP: ${error.message}`);
  process.exit(2);
}

let exitCode = 0;
/** The area running, and those done. */
let current = "the start";
const ran = new Set();
try {
  if (areas.length < AREAS.length) {
    console.log(`areas: ${areas.map((area) => area.name).join(", ")}`);
  }
  const names = new Set(areas.map((area) => area.name));
  const context = await startRun({
    checksForUpdates: names.has("updateCheck"),
  });
  context.ran = ran;
  let state = stateIndex("launched");
  for (const area of areas) {
    current = area.name;
    console.log(`area - ${area.name}`);
    const from = state;
    state = await reach(context, state, area.start);
    const before = AREAS[AREAS.indexOf(area) - 1]?.name;
    if (area.start === "session" && from === state && !ran.has(before))
      await shownSession(context);
    await area.run(context);
    if (area.leaves) state = Math.max(state, stateIndex(area.leaves));
    ran.add(area.name);
  }
  current = "the end";
  await noConnectionOfItsOwn(context.step);
  if (contrastFailures.size > 0) {
    const listed = [...contrastFailures].map(
      ([failure, where]) => `  ${failure} (at ${where})`,
    );
    fail(
      [`text under the contrast minimum (${listed.length}):`, ...listed].join(
        String.fromCharCode(10),
      ),
    );
  }
  console.log(
    "ok - every screen checked met the contrast minimum in both themes",
  );
  console.log("smoke test passed");
} catch (error) {
  console.error(`smoke test FAILED in ${current}: ${error.message}`);
  const left = areas.filter((area) => !ran.has(area.name));
  if (left.some((area) => area.name === current)) {
    console.error(`to repeat it: SMOKE_ONLY=${current} npm run smoke`);
    const after = left.filter((area) => area.name !== current);
    if (after.length > 0) {
      console.error(`not run: ${after.map((area) => area.name).join(", ")}`);
    }
  }
  exitCode = 1;
  // Before the app is killed below: a picture of every window (#73).
  const pictures = process.env.SMOKE_SCREENSHOTS;
  if (pictures) {
    // Bounded: a window that does not answer must not hold the run.
    await Promise.race([
      captureFailure(join(pictures, "failure")),
      sleep(90_000).then(() => {
        throw new Error("no answer within 90 s");
      }),
    ]).catch((captureError) =>
      console.error(`no pictures of the failure: ${captureError.message}`),
    );
  } else {
    console.error(
      "no pictures of the failure: set SMOKE_SCREENSHOTS to a folder to get a picture of every window and what each showed (failure/failed.txt)",
    );
  }
} finally {
  for (const child of children) child.kill();
  connections?.stop();
  releaseServer.close();
  rmSync(INSTALLED_MARKER, { force: true });
  rmSync(PORTABLE_MARKER, { force: true });
  await sleep(500);
  try {
    rmSync(userData, { recursive: true, force: true });
  } catch {
    // WebView2 can keep files locked for a moment; the folder is in temp.
  }
}
process.exit(exitCode);
