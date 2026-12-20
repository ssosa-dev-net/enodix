// What a session window asks of the main window (#86), as the shell
// receives it: the system ssh tab of a failed session (#129) is opened by
// the main window, which the shell is asked to tell.

import { expect, test } from "vitest";
import {
  askMainWindow,
  onMainWindowRequest,
  type MainRequested,
} from "./windows";
import { fakeShell, settle } from "../test/shell";

test("a session window asks the main window for the system ssh tab", async () => {
  const shell = fakeShell("session-1");
  await askMainWindow(3, { kind: "systemSsh" });
  expect(shell.called("main_window_request")).toEqual([
    {
      command: "main_window_request",
      args: { tab: 3, request: { kind: "systemSsh" } },
    },
  ]);
});

test("the main window hears the request with its host", async () => {
  const shell = fakeShell("main");
  const heard: MainRequested[] = [];
  await onMainWindowRequest((request) => heard.push(request));
  await shell.emit("main-window-request", {
    kind: "systemSsh",
    record: null,
    host: "Lab/old-r1.yaml",
  });
  await settle();
  expect(heard).toEqual([
    { kind: "systemSsh", record: null, host: "Lab/old-r1.yaml" },
  ]);
});
