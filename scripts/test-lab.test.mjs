import assert from "node:assert/strict";
import { test } from "node:test";
import { passed, readRecord, report } from "./test-lab.mjs";

const CHECKS = ["host keys", "telnet", "tunnel ports"];
const begun = (started) => ({
  started,
  checks: CHECKS,
  devices: [
    { name: "ceos1", platform: "ceos", second_login: false },
    { name: "ceos1-enable", platform: "ceos", second_login: true },
  ],
  nodes: [],
});
const ended = (check, ...findings) => ({
  check,
  findings: findings.map(([on, result, why = null]) => ({ on, result, why })),
});
const recordOf = (...lines) =>
  readRecord(lines.map((line) => JSON.stringify(line) + "\n").join(""));

const GOOD = [
  begun("host keys"),
  { device: "ceos1", version: "4.36.0.1F" },
  ended("host keys", ["ceos1", "passed"], ["ceos1-enable", "passed"]),
  begun("telnet"),
  ended("telnet", ["ceos1", "passed"], ["ceos1-enable", "not checked", "a|b"]),
  begun("tunnel ports"),
  { left_out: "tunnel ports", why: "no Python here" },
];
const RUN = {
  commit: "0123456789abcdef0123456789abcdef01234567",
  changed: false,
  date: "2026-12-24 20:00 UTC",
  partial: false,
  suitePassed: true,
};

test("a whole run passes when each check passed or was left out", () => {
  const record = recordOf(...GOOD);
  assert.equal(passed(record, RUN), true);
  const text = report(record, RUN);
  assert.match(text, /^# Containerlab device suite: passed$/m);
  assert.match(text, /Commit: 0123456789abcdef0123456789abcdef01234567$/m);
  assert.match(text, /^\| ceos1 \| ceos \| 4\.36\.0\.1F \|$/m);
  assert.match(text, /^\| ceos1-enable \| ceos \| \(a second login\) \|$/m);
  assert.match(
    text,
    /^\| telnet \| passed \| ceos1 \| {2}\| ceos1-enable: a\\\|b \|$/m,
  );
  assert.match(text, /^\| tunnel ports \| left out \|.*no Python here \|$/m);
  assert.doesNotMatch(text, /no evidence/);
});

test("a check that ran on no device, failed, broke off or never ran fails the run", () => {
  const start = GOOD.slice(0, 3);
  const end = GOOD.slice(5);
  for (const [lines, result] of [
    [
      [begun("telnet"), ended("telnet", ["ceos1", "not checked", "none"])],
      "not checked",
    ],
    [
      [
        begun("telnet"),
        ended("telnet", ["ceos1", "passed"], ["ceos1-enable", "failed"]),
      ],
      "FAILED",
    ],
    [[begun("telnet")], "FAILED"],
    [[], "not run"],
  ]) {
    const record = recordOf(...start, ...lines, ...end);
    assert.equal(passed(record, RUN), false);
    const text = report(record, RUN);
    assert.match(text, /^# Containerlab device suite: FAILED$/m);
    assert.match(text, new RegExp(`^\\| telnet \\| ${result} \\|`, "m"));
  }
});

test("a run whose suite failed has failed, whatever was recorded", () => {
  assert.equal(
    passed(recordOf(...GOOD), { ...RUN, suitePassed: false }),
    false,
  );
});

test("a run that left everything out checked nothing", () => {
  const lines = CHECKS.map((check) => ({ left_out: check, why: "x" }));
  const record = recordOf(begun("host keys"), ...lines);
  assert.equal(passed(record, RUN), false);
});

test("a run of some checks can pass, but says it is no evidence", () => {
  const record = recordOf(...GOOD.slice(0, 3));
  const run = { ...RUN, partial: true };
  assert.equal(passed(record, run), true);
  assert.match(report(record, run), /Only some of the checks/);
  assert.match(report(record, run), /^\| telnet \| not run \|/m);
  assert.match(
    report(recordOf(...GOOD), { ...RUN, changed: true }),
    /changes that are not in this commit/,
  );
});
