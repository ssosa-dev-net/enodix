// The host-key card for the system ssh tab's cases (#129): a host trusted
// only through a certificate authority that presented a plain key, and a
// host name a key cannot be remembered for.

import { flushSync, mount, tick, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { fakeShell, pastCardHold, settle } from "../test/shell";
import { rootAt, workspaceView } from "../test/workspace";
import { inventory } from "./inventory.svelte";
import type { WorkspaceRoot } from "./madeFor";
import HostKeyCheck from "./HostKeyCheck.svelte";
import type { HostKeyQuestion } from "./session";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
});

const question: HostKeyQuestion = {
  id: 1,
  host: "10.0.0.7",
  port: 22,
  key: { algorithm: "ssh-rsa", fingerprint: "SHA256:abc" },
  stored: [],
  certificate: null,
  moved: null,
};

async function show(asked: HostKeyQuestion) {
  const ondecide = vi.fn();
  shown = mount(HostKeyCheck, {
    target,
    props: { question: asked, ready: true, ondecide },
  });
  flushSync();
  await pastCardHold();
  flushSync();
  await tick();
  return ondecide;
}

const decision = (name: string) =>
  target.querySelector<HTMLButtonElement>(`[data-decision=${name}]`);

test("a plain key where a certificate was expected is warned of on its own, and Cancel has the keys", async () => {
  await show({ ...question, unvouched: true });
  const warning = target.querySelector("[data-host-key-unvouched]");
  expect(warning?.textContent).toContain("certificate authority");
  expect(warning?.textContent).toContain("plain key");
  // Not the message for a certificate that was not accepted.
  expect(target.querySelector("[data-host-certificate]")).toBeNull();
  expect(target.textContent).not.toContain("also presented");
  expect(document.activeElement).toBe(decision("cancel"));
});

test("a host whose key cannot be remembered is offered Trust once only", async () => {
  const ondecide = await show({
    ...question,
    host: "r1,core1",
    cannotRemember:
      '"r1,core1" is not a host name or address that can be remembered',
  });
  expect(decision("trustAndRemember")).toBeNull();
  expect(
    target.querySelector("[data-host-key-not-rememberable]")?.textContent,
  ).toContain("for this connection only");
  expect(document.activeElement).toBe(decision("trustOnce"));
  decision("trustOnce")!.click();
  expect(ondecide).toHaveBeenCalledWith("trustOnce");
});

test("an ordinary first key offers both, and Trust and remember has the keys", async () => {
  await show(question);
  expect(decision("trustAndRemember")).not.toBeNull();
  expect(target.querySelector("[data-host-key-unvouched]")).toBeNull();
  expect(target.querySelector("[data-host-key-not-rememberable]")).toBeNull();
  expect(document.activeElement).toBe(decision("trustAndRemember"));
});

test("a telnet device's untrusted TLS certificate is shown as a certificate, with its fingerprint and why (#133)", async () => {
  const ondecide = await show({
    ...question,
    port: 992,
    key: { algorithm: "TLS certificate", fingerprint: "SHA256:AB:CD" },
    tls: "it is self-signed, or signed by a certificate authority this computer does not trust",
  });
  const card = target.querySelector("[data-tls-certificate]");
  expect(card).not.toBeNull();
  expect(card?.getAttribute("aria-label")).toBe("Untrusted TLS certificate");
  expect(target.querySelector("h2")?.textContent).toBe(
    "Untrusted certificate for 10.0.0.7:992",
  );
  expect(target.querySelector("[data-tls-reason]")?.textContent).toContain(
    "it is self-signed",
  );
  expect(
    target.querySelector("[data-fingerprint=presented]")?.textContent,
  ).toBe("SHA256:AB:CD");
  // Not the SSH wording.
  expect(target.textContent).not.toContain("host key");
  decision("trustAndRemember")!.click();
  expect(ondecide).toHaveBeenCalledWith("trustAndRemember");
});

test("an SSH host key is never shown as a certificate", async () => {
  await show(question);
  expect(target.querySelector("[data-tls-certificate]")).toBeNull();
});

test("a workspace's CA file is asked about with its path, hash and authorities, and Cancel has the keys (#133)", async () => {
  const ondecide = await show({
    ...question,
    port: 992,
    key: { algorithm: "TLS CA file", fingerprint: "SHA256:CA:FE" },
    caFile: {
      path: "C:/lab/certs/root.pem",
      authorities: [
        { subject: "CN=Lab root, O=Example", fingerprint: "SHA256:01:02" },
        { subject: "CN=Lab issuing", fingerprint: "SHA256:03:04" },
      ],
    },
  });
  const card = target.querySelector("[data-ca-file]");
  expect(card?.getAttribute("aria-label")).toBe("Workspace CA file");
  expect(target.querySelector("[data-tls-certificate]")).toBeNull();
  expect(target.querySelector("[data-ca-file-path]")?.textContent).toBe(
    "C:/lab/certs/root.pem",
  );
  expect(
    target.querySelector("[data-fingerprint=presented]")?.textContent,
  ).toBe("SHA256:CA:FE");
  const authorities = [
    ...target.querySelectorAll("[data-ca-file-authority]"),
  ].map((row) => row.textContent?.replace(/\s+/g, " ").trim());
  expect(authorities).toEqual([
    "CN=Lab root, O=Example SHA256:01:02",
    "CN=Lab issuing SHA256:03:04",
  ]);
  expect(decision("trustOnce")?.textContent?.trim()).toBe("Use once");
  expect(decision("trustAndRemember")?.textContent?.trim()).toBe(
    "Approve and remember",
  );
  expect(target.querySelector("[data-ca-file-scope]")?.textContent).toMatch(
    /for every host that\s+names it/,
  );
  // Approving a CA file is never one Enter away.
  expect(document.activeElement).toBe(decision("cancel"));
  decision("trustAndRemember")!.click();
  expect(ondecide).toHaveBeenCalledWith("trustAndRemember");
});

const proxyCommand: HostKeyQuestion = {
  ...question,
  key: { algorithm: "proxy command", fingerprint: "/usr/bin/ssh" },
  proxyCommand: {
    command: "ssh -W %h:%p bastion",
    program: "/usr/bin/ssh",
    sha256: "SHA256:AB:CD",
    args: ["-W", "%h:%p", "bastion"],
    argv: ["-W", "10.0.0.7:22", "bastion"],
  },
};

test("a proxy command is asked about with its exact program and arguments, and Cancel has the keys (#127)", async () => {
  const ondecide = await show(proxyCommand);
  const card = target.querySelector("[data-proxy-command]");
  expect(card?.getAttribute("aria-label")).toBe("Proxy command");
  expect(target.querySelector("h2")?.textContent).toBe(
    "Run a program to reach 10.0.0.7:22?",
  );
  expect(
    target.querySelector("[data-proxy-command-program]")?.textContent,
  ).toBe("/usr/bin/ssh");
  const args = [...target.querySelectorAll("[data-proxy-command-arg]")].map(
    (arg) => arg.textContent,
  );
  expect(args).toEqual(["-W", "10.0.0.7:22", "bastion"]);
  expect(
    target.querySelector("[data-proxy-command-setting]")?.textContent,
  ).toBe("ssh -W %h:%p bastion");
  expect(target.querySelector("[data-proxy-command-sha256]")?.textContent).toBe(
    "SHA256:AB:CD",
  );
  // What Always run covers is said before it is chosen.
  expect(
    target
      .querySelector("[data-proxy-command-scope]")
      ?.textContent?.replace(/\s+/g, " "),
  ).toContain("for every host it is used on");
  // Not a host key's or a certificate's wording.
  expect(target.querySelector("[data-fingerprint]")).toBeNull();
  expect(target.querySelector("[data-ca-file]")).toBeNull();
  expect(decision("trustOnce")?.textContent?.trim()).toBe("Run once");
  expect(decision("trustAndRemember")?.textContent?.trim()).toBe("Always run");
  // Running a program is never one Enter away.
  expect(document.activeElement).toBe(decision("cancel"));
  decision("trustOnce")!.click();
  expect(ondecide).toHaveBeenCalledWith("trustOnce");
});

test("a proxy command with no arguments says so, and Cancel runs nothing (#127)", async () => {
  const ondecide = await show({
    ...proxyCommand,
    proxyCommand: {
      command: "/opt/relay",
      program: "/opt/relay",
      sha256: "SHA256:01:02",
      args: [],
      argv: [],
    },
  });
  expect(target.querySelector("[data-proxy-command-args]")?.textContent).toBe(
    "none",
  );
  decision("cancel")!.click();
  expect(ondecide).toHaveBeenCalledWith("cancel");
});

const antiIdle: HostKeyQuestion = {
  ...question,
  key: { algorithm: "anti-idle text", fingerprint: "ab12" },
  antiIdle: {
    shown: "show clock\\r",
    bytes: 11,
    everySecs: 60,
    production: false,
  },
};

test("an anti-idle text is shown written out, and Do not send has the keys (#340)", async () => {
  const ondecide = await show(antiIdle);
  const card = target.querySelector("[data-anti-idle]");
  expect(card?.getAttribute("data-anti-idle")).toBe("");
  expect(target.querySelector("[data-anti-idle-text]")?.textContent).toBe(
    "show␠clock\\r",
  );
  expect(target.textContent?.replace(/\s+/g, " ")).toContain("11 bytes");
  expect(target.textContent?.replace(/\s+/g, " ")).toContain(
    "after every 60 seconds",
  );
  expect(target.querySelector("[data-anti-idle-production]")).toBeNull();
  expect(decision("cancel")?.textContent?.trim()).toBe("Do not send");
  expect(decision("trustOnce")?.textContent?.trim()).toBe("Send in this tab");
  expect(decision("trustAndRemember")?.textContent?.trim()).toBe("Always send");
  expect(document.activeElement).toBe(decision("cancel"));
  decision("cancel")!.click();
  expect(ondecide).toHaveBeenCalledWith("cancel");
});

test("an anti-idle text for a production host says so, and one asked in each tab offers it once only", async () => {
  await show({
    ...antiIdle,
    moved: "r1 was 10.0.0.1 and is now 10.0.0.7",
    cannotRemember:
      "it holds a line break, so it runs what is on the command line",
    antiIdle: { ...antiIdle.antiIdle!, production: true },
  });
  expect(
    target.querySelector("[data-anti-idle]")?.getAttribute("data-anti-idle"),
  ).toBe("production");
  expect(
    target.querySelector("[data-anti-idle-production]")?.textContent,
  ).toContain("production");
  expect(decision("trustAndRemember")).toBeNull();
  expect(
    target.querySelector("[data-host-key-not-rememberable]")?.textContent,
  ).toContain("asked about in each tab");
  // The address note is about logins, not this text.
  expect(target.querySelector("[data-host-key-moved]")).toBeNull();
});

test("an anti-idle text of one space is shown as a space, in the singular", async () => {
  await show({
    ...antiIdle,
    antiIdle: { shown: " ", bytes: 1, everySecs: 1, production: false },
  });
  expect(target.querySelector("[data-anti-idle-text]")?.textContent).toBe("␠");
  expect(target.textContent?.replace(/\s+/g, " ")).toContain("1 byte,");
  expect(target.textContent?.replace(/\s+/g, " ")).toContain(
    "after every second",
  );
});

test("Enter held down from the card before never takes Trust once (#350)", async () => {
  const ondecide = vi.fn();
  shown = mount(HostKeyCheck, {
    target,
    props: {
      question: { ...question, cannotRemember: "it is asked each time" },
      ready: true,
      ondecide,
    },
  });
  flushSync();
  const enter = (init: KeyboardEventInit) => {
    const event = new KeyboardEvent("keydown", {
      key: "Enter",
      code: "Enter",
      bubbles: true,
      cancelable: true,
      ...init,
    });
    (document.activeElement ?? document.body).dispatchEvent(event);
    return event;
  };
  enter({});
  await pastCardHold();
  flushSync();
  await tick();
  expect(document.activeElement).toBe(decision("trustOnce"));
  // The key repeats on the focused button: the button never sees it, so
  // the browser does not press it.
  const pressed = vi.fn();
  decision("trustOnce")!.addEventListener("keydown", pressed);
  expect(enter({ repeat: true }).defaultPrevented).toBe(true);
  expect(enter({}).defaultPrevented).toBe(true);
  expect(pressed).not.toHaveBeenCalled();
  expect(ondecide).not.toHaveBeenCalled();
  // Released and pressed again, it reaches the button.
  document.activeElement!.dispatchEvent(
    new KeyboardEvent("keyup", { key: "Enter", code: "Enter", bubbles: true }),
  );
  expect(enter({}).defaultPrevented).toBe(false);
  expect(pressed).toHaveBeenCalledOnce();
});

// Trust is decided by this card: it names a host only where the address can
// be no other device.
test.each<[string, Partial<HostKeyQuestion>, WorkspaceRoot | null, string]>([
  ["its own host", {}, rootAt("/ws"), "sw1 (10.0.0.7:22)"],
  ["another port", { port: 2202 }, rootAt("/ws"), "10.0.0.7:2202"],
  ["another workspace's session", {}, rootAt("/other"), "10.0.0.7:22"],
  ["a quick connection", {}, null, "10.0.0.7:22"],
  [
    "an address of two hosts",
    { host: "10.0.0.8" },
    rootAt("/ws"),
    "10.0.0.8:22",
  ],
])(
  "the card names the host of %s, or the address",
  async (_, asked, workspace, named) => {
    const shell = fakeShell();
    shell.answer("settings_resolve", () => ({
      port: { value: 22, origin: "default" },
    }));
    inventory.workspace = workspaceView("/ws", [
      { id: "a.yaml", name: "sw1", address: "10.0.0.7" },
      { id: "b.yaml", name: "sw2", address: "10.0.0.8" },
      { id: "c.yaml", name: "sw3", address: "10.0.0.8" },
    ]);
    shown = mount(HostKeyCheck, {
      target,
      props: {
        question: { ...question, ...asked },
        ready: true,
        workspace,
        ondecide: () => {},
      },
    });
    flushSync();
    await settle();
    expect(target.querySelector("h2")?.textContent?.trim()).toBe(
      `First connection to ${named}`,
    );
    inventory.workspace = null;
  },
);
