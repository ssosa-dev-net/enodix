// Tests of how the smoke test is put together, which need no Windows and no
// app (`npm run smoke:check`): the table of areas, what a run takes from it,
// and that no file uses a name it neither has nor imports. That a run fails
// on such a name would show only on Windows, after twenty minutes.

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { JSDOM } from "jsdom";
import ts from "typescript";

import { AREAS } from "./areas.mjs";
import { sendWaitingLogins, sendWaitingProfile } from "./helpers.mjs";
import { groupsOf, planned } from "./plan.mjs";
import { stateIndex } from "./start.mjs";

const names = (areas) => areas.map((area) => area.name);

test("each area has a name of its own, a known state and earlier needs", () => {
  const before = new Set();
  for (const area of AREAS) {
    assert.ok(!before.has(area.name), `${area.name} is there twice`);
    stateIndex(area.start);
    if (area.leaves)
      assert.ok(stateIndex(area.leaves) > stateIndex(area.start), area.name);
    for (const need of area.needs ?? [])
      assert.ok(before.has(need), `${area.name} needs ${need} before it`);
    assert.equal(typeof area.run, "function");
    before.add(area.name);
  }
});

test("a whole run takes every area, in the table's order", () => {
  assert.deepEqual(planned(AREAS), AREAS);
});

test("CI runs every group on a pull request", () => {
  const workflow = readFileSync(".github/workflows/ci.yml", "utf8");
  const listed = /'pull_request' && '(\["[^']*\])' \|\|/.exec(workflow);
  assert.ok(listed, "ci.yml lists the groups of a pull request");
  assert.deepEqual(JSON.parse(listed[1]), groupsOf(AREAS));
});

test("the groups together take every area", () => {
  const taken = new Set(
    groupsOf(AREAS).flatMap((group) => names(planned(AREAS, { group }))),
  );
  assert.deepEqual(new Set(names(AREAS)), taken);
});

const table = [
  { name: "a", group: "one" },
  { name: "b", group: "one", needs: ["a"] },
  { name: "c", group: "two", needs: ["b"] },
  { name: "d", group: "two" },
];

test("an area brings what it needs, and what that needs", () => {
  assert.deepEqual(names(planned(table, { only: "c" })), ["a", "b", "c"]);
  assert.deepEqual(names(planned(table, { only: "d, a" })), ["a", "d"]);
  assert.deepEqual(names(planned(table, { group: "one" })), ["a", "b"]);
  assert.deepEqual(names(planned(table, { group: "two" })), names(table));
});

test("an unknown name is refused, with those there are", () => {
  assert.throws(() => planned(table, { only: "e" }), /no area e: .*a, b, c, d/);
  assert.throws(() => planned(table, { group: "x" }), /no group x: .*one, two/);
});

test("no file of the smoke test uses a name it does not have", () => {
  const folder = import.meta.dirname;
  const files = readdirSync(folder)
    .filter((file) => file.endsWith(".mjs"))
    .map((file) => join(folder, file));
  files.push(join(folder, "..", "smoke.mjs"));
  const program = ts.createProgram(files, {
    allowJs: true,
    checkJs: true,
    noEmit: true,
    target: ts.ScriptTarget.ESNext,
    module: ts.ModuleKind.NodeNext,
    lib: ["lib.esnext.d.ts", "lib.dom.d.ts"],
    types: [],
  });
  // Node's own, which have no types here.
  const node = new Set(["process", "Buffer"]);
  const wrong = program
    .getSemanticDiagnostics()
    // "Cannot find name", in its variants.
    .filter(({ code }) => [2304, 2552, 2580, 2591, 18004].includes(code))
    .filter(
      ({ file, start, length }) =>
        !node.has(file.text.slice(start, start + length)),
    )
    .filter(({ file, start }) => !inImport(file, start))
    .map(
      ({ file, start, messageText }) =>
        `${file.fileName}:${file.getLineAndCharacterOfPosition(start).line + 1}: ${ts.flattenDiagnosticMessageText(messageText, " ")}`,
    );
  assert.deepEqual(wrong, []);
});

// A stand-in for the real notice and shell around a reload/approval. The
// DOM stays folded and stale after the yes until the next refresh; when the
// test tries to reach that old Review button, it disappears. Mouse geometry
// is stubbed, but the helper still drives real DOM controls.
function waitingNotice(hosts, initiallyReady, otherProfile = false) {
  const dom = new JSDOM("", { runScripts: "outside-only" });
  const { window } = dom;
  const { document } = window;
  const clicks = [];
  const checked = [];
  let ready = initiallyReady;
  let approved = false;
  let hit;
  let stale = false;
  let approvalVisible = false;

  const show = (open = false) => {
    const shown = ready ? hosts : hosts.slice(0, 1);
    document.body.innerHTML = `<aside data-logins-waiting>
      <p class="title">${shown.length + Number(otherProfile)} stored logins wait for your yes</p>
      <button data-logins-waiting-action="review" aria-expanded="${open}">Review</button>
      ${
        open
          ? `<section data-logins-waiting-profile="jobs-login"><details>
        <summary>Profile</summary><ul>${shown.map((host) => `<li data-logins-waiting-change="${host}"></li>`).join("")}</ul>
      </details><button data-logins-waiting-accept disabled>Send</button></section>`
          : ""
      }
      ${
        open && otherProfile
          ? `<section data-logins-waiting-profile="another-profile"><details>
        <summary>Another profile</summary><ul><li data-logins-waiting-change="other/r1.yaml"></li></ul>
      </details><button data-logins-waiting-accept>Send</button></section>`
          : ""
      }
    </aside>`;
    document.querySelector("button").onclick = () => {
      clicks.push("review");
      show(true);
    };
    if (open) {
      document.querySelector("summary").onclick = () => {
        clicks.push("open");
        document.querySelector("[data-logins-waiting-accept]").disabled = false;
      };
      document.querySelector("[data-logins-waiting-accept]").onclick = () => {
        clicks.push("accept");
        approved = true;
        stale = true;
        show();
      };
      if (otherProfile) {
        document.querySelector(
          '[data-logins-waiting-profile="another-profile"] button',
        ).onclick = () => {
          clicks.push("unrelated accept");
        };
      }
      // Existing tests only exercise the intended profile, and its button
      // remains the first approval control.
    }
  };
  show();
  window.HTMLElement.prototype.scrollIntoView = function () {
    // An IPC refresh drops the old card while a second review click is
    // about to be located, as the failure's missing control describes.
    if (stale && this.matches("[data-logins-waiting-action=review]")) {
      document.body.innerHTML = "";
    }
    hit = this;
  };
  window.HTMLElement.prototype.getBoundingClientRect = () => ({
    x: 10,
    y: 10,
    left: 10,
    top: 10,
    right: 30,
    bottom: 30,
  });
  document.elementFromPoint = () => hit;
  window.__TAURI_INTERNALS__ = {
    invoke(command, args) {
      if (command === "logins_waiting") {
        const waiting = (approved ? [] : ready ? hosts : hosts.slice(0, 1)).map(
          (host) => ({
            host,
            profile: "jobs-login",
          }),
        );
        if (otherProfile)
          waiting.push({ host: "other/r1.yaml", profile: "another-profile" });
        if (!ready) {
          ready = true;
          show();
        }
        if (approved) {
          // A refresh eventually removes the old group, without removing
          // an unrelated profile that still legitimately waits.
          document.body.innerHTML = otherProfile
            ? `<aside data-logins-waiting><p class="title">1 stored login waits for your yes</p><button data-logins-waiting-action="review" aria-expanded="false">Review</button></aside>`
            : "";
        }
        return waiting;
      }
      if (command === "workspace_current") return { root: "workspace" };
      assert.equal(command, "host_login");
      checked.push(args.id);
      // The first post-click read still says the approval is pending.
      // The helper must wait until the real ready response for every host.
      const visible = approved && approvalVisible;
      approvalVisible = approved;
      return visible
        ? { kind: "profile", profile: "jobs-login" }
        : { kind: "moved" };
    },
  };
  const evaluate = async (expression) => window.eval(expression);
  evaluate.devtools = {
    async send(method, { expression, type }) {
      if (method === "Runtime.evaluate")
        return { result: { value: await evaluate(expression) } };
      if (type === "mouseReleased") hit.click();
    },
  };
  return { evaluate, clicks, checked, close: () => dom.window.close() };
}

test("the table fixture waits for every new login and does not review a stale card after its yes", async () => {
  const hosts = [
    "Tables/tbl-r1.yaml",
    "Tables/tbl-r2.yaml",
    "Tables/tbl-r3.yaml",
  ];
  const old = waitingNotice(hosts, true);
  try {
    // The previous helper tries to click the folded but stale notice again.
    await assert.rejects(
      sendWaitingLogins(old.evaluate, "the Tables hosts"),
      /review.*not on screen/,
    );
    assert.deepEqual(old.clicks, ["review", "open", "accept"]);
  } finally {
    old.close();
  }

  const fixture = waitingNotice(hosts, false, true);
  try {
    await sendWaitingProfile(fixture.evaluate, "jobs-login", hosts);
    assert.deepEqual(fixture.clicks, ["review", "open", "accept"]);
    assert.deepEqual(fixture.checked, [hosts[0], ...hosts]);
  } finally {
    fixture.close();
  }
});

/** Whether `position` is in an import (of node:fs and the like). */
function inImport(file, position) {
  return file.statements.some(
    (statement) =>
      ts.isImportDeclaration(statement) &&
      statement.pos <= position &&
      position < statement.end,
  );
}
