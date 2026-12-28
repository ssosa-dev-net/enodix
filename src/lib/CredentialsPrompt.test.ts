// The form that asks for a host's login says where it goes, and hands that
// on with the login: the core sends it nowhere else.

import { flushSync, mount, unmount } from "svelte";
import { expect, test, vi } from "vitest";
import CredentialsPrompt from "./CredentialsPrompt.svelte";
import { fakeShell, settle } from "../test/shell";
import { rootAt } from "../test/workspace";
import type { Host } from "./workspace";

test("the login goes on with the address and port the form shows", async () => {
  const shell = fakeShell();
  shell.answer("settings_resolve", () => ({
    port: { value: 2222, origin: "host" },
  }));
  const target = document.createElement("div");
  document.body.append(target);
  const onconnect = vi.fn();
  const shown = mount(CredentialsPrompt, {
    target,
    props: {
      workspace: rootAt("/ws"),
      host: { id: "r1.yaml", name: "r1", address: "10.0.0.1" } as Host,
      missingProfile: null,
      onconnect,
      onprofile: () => {},
      oncancel: () => {},
    },
  });
  flushSync();
  await settle();
  expect(target.textContent).toContain("SSH to 10.0.0.1:2222");

  for (const [name, text] of [
    ["username", "admin"],
    ["password", "typed"],
  ]) {
    const input = target.querySelector<HTMLInputElement>(`[name=${name}]`)!;
    input.value = text;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  }
  target.querySelector("form")!.requestSubmit();
  flushSync();

  expect(onconnect).toHaveBeenCalledExactlyOnceWith(
    { username: "admin", password: "typed" },
    { address: "10.0.0.1", port: 2222 },
  );
  unmount(shown);
  target.remove();
});
