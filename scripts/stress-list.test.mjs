// Tests of the list of tests that fail under load (`npm run stress:check`).

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  again,
  failuresIn,
  listOf,
  markdown,
  withTonight,
} from "./stress-list.mjs";

// As cargo-nextest 0.9.152 writes it for `--stress-count 2`, shortened.
const REPORT = `<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-run" tests="8" skipped="0" failures="4" errors="0">
    <testsuite name="enodix-core::jobs@stress-0" tests="4" failures="3">
        <testcase name="passes" classname="enodix-core::jobs" time="0.019"/>
        <testcase name="late" classname="enodix-core::jobs" time="0.018">
            <failure message="thread &apos;late&apos; (12) panicked at a.rs:3:19" type="test failure with exit code 101">thread &apos;late&apos; (12) panicked at a.rs:3:19:
took &lt;1 s&gt; | &quot;more&quot;
note: run with \`RUST_BACKTRACE=1\` environment variable to display a backtrace</failure>
            <system-out>
running 1 test
</system-out>
        </testcase>
        <testcase name="aborts" classname="enodix-core::jobs" time="0.024">
            <failure type="test abort"/>
        </testcase>
        <testcase name="hangs" classname="enodix-core::jobs" time="600.1">
            <failure type="test timeout"/>
        </testcase>
    </testsuite>
    <testsuite name="enodix-core::jobs@stress-1" tests="4" failures="1">
        <testcase name="passes" classname="enodix-core::jobs" time="0.019"/>
        <testcase name="late" classname="enodix-core::jobs" time="0.018">
            <failure type="test failure with exit code 101">thread &apos;late&apos; (15) panicked at a.rs:3:19:
something else</failure>
        </testcase>
        <testcase name="aborts" classname="enodix-core::jobs" time="0.024"/>
    </testsuite>
    <testsuite name="enodix@stress-1" tests="1" failures="0">
        <testcase name="tests::late" classname="enodix" time="0.018"/>
    </testsuite>
</testsuites>
`;

const night = (at, failed) => ({
  at: `${at}T03:23:00.000Z`,
  commit: "abc",
  rounds: 5,
  failed: Object.fromEntries(
    Object.entries(failed).map(([name, times]) => [name, { times, said: at }]),
  ),
});

test("each test that failed is counted over the rounds, with what it said first", () => {
  assert.deepEqual(failuresIn(REPORT), {
    "enodix-core::jobs late": { times: 2, said: 'took <1 s> | "more"' },
    "enodix-core::jobs aborts": { times: 1, said: "test abort" },
    "enodix-core::jobs hangs": { times: 1, said: "test timeout" },
  });
});

test("the worst comes first, over all the nights kept", () => {
  const nights = [
    night("2026-12-24", { a: 1, b: 2 }),
    night("2026-12-25", { b: 2, c: 3 }),
  ];
  assert.deepEqual(
    listOf(nights).map(({ name, tonight, times, said }) => [
      name,
      tonight,
      times,
      said,
    ]),
    [
      ["b", 2, 4, "2026-12-25"],
      ["c", 3, 3, "2026-12-25"],
      ["a", 0, 1, "2026-12-24"],
    ],
  );
});

test("a night older than a month is dropped", () => {
  const tonight = night("2026-12-31", {});
  const kept = withTonight(
    [night("2026-11-30", { a: 1 }), night("2026-12-01", { b: 1 })],
    tonight,
  );
  assert.deepEqual(kept, [night("2026-12-01", { b: 1 }), tonight]);
});

test("only a test that fails again fails the run", () => {
  const names = (nights) => again(listOf(nights)).map((test) => test.name);
  assert.deepEqual(names([night("2026-12-24", { a: 1 })]), []);
  assert.deepEqual(names([night("2026-12-24", { a: 2 })]), ["a"]);
  const before = night("2026-12-24", { a: 1, b: 2 });
  assert.deepEqual(names([before, night("2026-12-25", { a: 1 })]), ["a"]);
  assert.deepEqual(names([before, night("2026-12-25", {})]), []);
});

test("the summary is one row a test, whatever it said", () => {
  const tonight = { ...night("2026-12-24", {}), failed: failuresIn(REPORT) };
  const text = markdown([tonight], "linux x64");
  assert.match(text, /^### Tests under load \(linux x64\)$/m);
  assert.match(
    text,
    /^\| enodix-core::jobs late \| 2 \| 2 \| 2026-12-24 \| took &lt;1 s> \\\| "more" \|$/m,
  );
  assert.equal(text.match(/^\| enodix-core/gm).length, 3);
  assert.match(
    markdown([night("2026-12-24", {})], "linux x64"),
    /None failed \(rounds in this run: 5, in all 1 kept: 5\)\./,
  );
});
