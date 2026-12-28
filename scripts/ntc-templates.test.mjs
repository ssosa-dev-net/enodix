import assert from "node:assert/strict";
import { test } from "node:test";
import { linksIn } from "./ntc-templates.mjs";

test("a symbolic link among what is copied is found", () => {
  const listing = [
    "100644 blob 1111\tLICENSE",
    "120000 blob 2222\tntc_templates/templates/x.textfsm",
    "100644 blob 3333\tntc_templates/templates/index",
    "120000 blob 4444\ttests/other",
    "120000 blob 5555\tntc_templates",
  ].join("\n");
  assert.deepEqual(linksIn(listing), [
    "ntc_templates/templates/x.textfsm",
    "ntc_templates",
  ]);
  assert.deepEqual(linksIn(""), []);
});
