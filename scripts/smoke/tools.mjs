// Areas of the end-to-end smoke test (scripts/smoke.mjs). The Network tools tab.

import { rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  CTRL,
  checkContrast,
  closeTabOf,
  fail,
  mouseClick,
  paletteChoose,
  pressKey,
  showSideView,
  until,
  workspace,
} from "./helpers.mjs";

// ---- Network tools (#685): ping and traceroute from a host's context
// menu, to this computer's own address only; for a host behind a jump host
// the tab warns and sends nothing until asked; the subnet calculator and
// the MAC lookup from the palette.
export async function networkTools({ evaluate, step }) {
  const json = JSON.stringify;
  const exists = (selector) =>
    evaluate(`!!document.querySelector(${json(selector)})`);
  const text = (selector) =>
    evaluate(
      `document.querySelector(${json(selector)})?.textContent.replace(/\\s+/g, " ").trim() ?? ""`,
    );
  // Each host has a tab of its own, and one is for no host: "".
  const tabOf = (id) => `.slot.view [data-view=tools][data-host="${id}"]`;
  let tab = tabOf("tools-near.yaml");
  const inTab = (selector) => `${tab} ${selector}`;
  const type = (name, value) =>
    evaluate(`(() => {
      const input = document.querySelector(${json(tab)} + " [name=" + ${json(name)} + "]");
      input.value = ${json(value)};
      input.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);

  // At the top of the workspace: in a whole row the Lab folder is gone by
  // now (`editInventory` deletes it).
  const host = async (name, extra = "") => {
    const file = join(workspace, `${name}.yaml`);
    writeFileSync(file, `name: ${name}\naddress: 127.0.0.1\n${extra}`);
    const row = `nav [data-host="${name}.yaml"]`;
    await until(`${name} in the tree`, () => exists(row));
    return { file, row };
  };
  const fromMenu = async (row, tool) => {
    await mouseClick(evaluate, row, { button: "right" });
    const entry = `[role=menu] [data-menu=${tool}]`;
    await until(`${tool} in the context menu`, () => exists(entry));
    await mouseClick(evaluate, entry);
  };
  const fromPalette = async (query, id) => {
    await pressKey(evaluate, "k", "KeyK", CTRL);
    await until("the palette", () => exists("input[name=palette-query]"));
    await paletteChoose(evaluate, query, `[data-palette-command="${id}"]`);
  };
  const finished = async (kind) => {
    await until(`the ${kind} finished`, () =>
      exists(inTab(`[data-probe=${kind}]:not([data-probe-state=running])`)),
    );
    const state = await evaluate(
      `document.querySelector(${json(inTab(`[data-probe=${kind}]`))}).dataset.probeState`,
    );
    if (state !== "done")
      fail(`the ${kind}: ${await text(inTab(`[data-probe=${kind}]`))}`);
  };

  await showSideView(evaluate, "hosts");
  const near = await host("tools-near");
  const far = await host("tools-far", "jump_host: tools-near.yaml\n");

  step("Network tools: ping and traceroute from a host's menu");
  await fromMenu(near.row, "ping");
  await finished("ping");
  const answers = await evaluate(
    `document.querySelectorAll(${json(inTab("[data-ping][data-answer=reply]"))}).length`,
  );
  if (answers < 1)
    fail(
      `no answer from this computer: ${await text(inTab("[data-tool=ping]"))}`,
    );
  if (await exists(inTab("[data-tool=ping] [data-probe-warning]")))
    fail("a host reached straight has the warning of one behind another");
  await checkContrast(evaluate, "Network tools, ping");

  await fromMenu(near.row, "traceroute");
  await finished("trace");
  const hop = await text(inTab("[data-hop]"));
  if (!hop.includes("127.0.0.1")) fail(`the traceroute's first hop: ${hop}`);
  await checkContrast(evaluate, "Network tools, traceroute");

  step("Network tools: a host behind a jump host warns and waits");
  await closeTabOf(evaluate, tab);
  tab = tabOf("tools-far.yaml");
  await fromMenu(far.row, "ping");
  await until("the warning", () =>
    exists(inTab("[data-tool=ping] [data-probe-warning]")),
  );
  const warning = await text(inTab("[data-tool=ping] [data-probe-warning]"));
  if (!warning.includes("tools-near")) fail(`the warning: ${warning}`);
  // One started wrongly would take a moment to show.
  await sleep(500);
  if (await exists(inTab("[data-tool=ping] [data-probe]")))
    fail("a ping went out for a host behind a jump host, unasked");
  await checkContrast(evaluate, "Network tools, the warning");

  step("Network tools: subnet and MAC address from the palette");
  await closeTabOf(evaluate, tab);
  tab = tabOf("");
  await fromPalette("subnet", "subnet");
  await until("the subnet calculator", () =>
    exists(inTab("[data-tool=subnet]:not([hidden]) input[name=subnet]")),
  );
  await type("subnet", "10.1.2.77/26");
  await until("the subnet worked out", () =>
    exists(inTab('[data-subnet="10.1.2.64/26"]')),
  );
  await checkContrast(evaluate, "Network tools, subnet");
  await fromPalette("mac vendor", "mac");
  await until("the MAC lookup", () =>
    exists(inTab("[data-tool=mac]:not([hidden]) [name=mac]")),
  );
  await type("mac", "0000.0c12.3456");
  await until("the vendor", async () =>
    (await text(inTab("[data-mac-vendor]"))).includes("Cisco"),
  );
  if (!/\d{4}/.test(await text(inTab("[data-mac-list-date]"))))
    fail("the MAC lookup does not say how old its list is");
  await checkContrast(evaluate, "Network tools, MAC addresses");

  await closeTabOf(evaluate, tab);
  for (const { file, row } of [far, near]) {
    rmSync(file);
    await until(`${row} gone`, async () => !(await exists(row)));
  }
}
