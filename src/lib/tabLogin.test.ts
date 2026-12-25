// What a tab does with the login of its host, before it asks for one.

import { expect, test } from "vitest";
import { loginToType } from "./tabLogin";
import { fakeShell } from "../test/shell";
import { rootAt } from "../test/workspace";

test("no login is asked for a host whose jump host cannot be read (#620)", async () => {
  const shell = fakeShell();
  const reason = "the jump host of r1.yaml cannot be read";
  shell.answer("host_login", () => ({ kind: "unreadable", reason }));
  await expect(loginToType(rootAt("/ws"), "r1.yaml")).rejects.toBe(reason);

  shell.answer("host_login", () => ({ kind: "prompt" }));
  await expect(loginToType(rootAt("/ws"), "r1.yaml")).resolves.toEqual({
    why: null,
  });
});
