// The SFTP server in the window (#137): the status line shows it for as
// long as it listens, beside the TFTP server, with a Stop button; the
// panel starts it read only for the open sessions' devices by default,
// shows the login and host keys made for that start, and the log.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import StatusLine from "./StatusLine.svelte";
import SftpPanel from "./SftpPanel.svelte";
import type { LoginServerOffer } from "./serve";
import { sftp, type SftpStatus } from "./sftp.svelte";
import { tftp } from "./tftp.svelte";
import { fakeShell, settle } from "../test/shell";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  target = document.createElement("div");
  document.body.append(target);
  sftp.status = null;
  tftp.status = null;
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
});

function running(overrides: Partial<SftpStatus> = {}): SftpStatus {
  const now = Date.now();
  return {
    address: "192.0.2.10:22",
    folder: "C:\\images",
    username: "kq7mzr2a",
    password: "h3nw8tq4zx2c9vbe",
    hostKeys: [
      { algorithm: "ssh-ed25519", fingerprint: "SHA256:abc" },
      { algorithm: "ecdsa-sha2-nistp256", fingerprint: "SHA256:def" },
    ],
    allowWrite: false,
    maxUpload: 64 * 1024 * 1024,
    maxTotalUpload: 1024 * 1024 * 1024,
    maxUploadFiles: 200,
    uploadedBytes: 0,
    uploadedFiles: 0,
    partialsLeft: [],
    peers: ["192.0.2.1"],
    peersFollowSessions: true,
    startedAt: now,
    stopsAt: now + 30 * 60 * 1000,
    ended: null,
    connections: 0,
    notAllowed: 0,
    dropped: 0,
    failedLogins: 0,
    barred: [],
    log: [],
    ...overrides,
  };
}

const OFFER: LoginServerOffer = {
  addresses: [
    { address: "198.51.100.5", interface: "Wi-Fi", facesADevice: false },
    { address: "192.0.2.10", interface: "Ethernet", facesADevice: true },
    { address: "127.0.0.1", interface: "Loopback", facesADevice: false },
  ],
  suggested: "192.0.2.10",
  devices: [
    { host: "192.0.2.1", reach: { kind: "direct", address: "192.0.2.1" } },
    { host: "10.9.9.9", reach: { kind: "jumpHost" } },
  ],
  port: 22,
  minutes: 30,
  maxMinutes: 120,
  maxUpload: 64 * 1024 * 1024,
  maxTotalUpload: 1024 * 1024 * 1024,
  maxUploadFiles: 200,
};

test("the status line shows a listening SFTP server, opens its panel and stops it", async () => {
  let status: SftpStatus | null = running();
  const shell = fakeShell();
  shell.answer("sftp_status", () => status);
  shell.answer("sftp_stop", () => {
    status = { ...running(), ended: "stopped" };
    return status;
  });
  let opened = 0;
  shown = mount(StatusLine, {
    target,
    props: { vault: null, session: null, onsftp: () => opened++ },
  });
  await settle();

  const item = target.querySelector<HTMLElement>("[data-status-sftp]");
  expect(item?.dataset.statusSftp).toBe("192.0.2.10:22");
  expect(item?.textContent).toContain("SFTP 192.0.2.10:22 · 30 min");
  expect(target.querySelector("[data-status-tftp]")).toBeNull();
  item!.click();
  expect(opened).toBe(1);

  target.querySelector<HTMLButtonElement>("[data-sftp-stop]")!.click();
  await settle();
  expect(shell.called("sftp_stop")).toHaveLength(1);
  expect(target.querySelector("[data-status-sftp]")).toBeNull();
  expect(target.querySelector("[data-sftp-stop]")).toBeNull();
});

test("a stopped SFTP server is not in the status line", async () => {
  fakeShell();
  sftp.status = running({ ended: "timeUp" });
  shown = mount(StatusLine, { target, props: { vault: null, session: null } });
  await settle();
  expect(target.querySelector("[data-status-sftp]")).toBeNull();

  sftp.status = running();
  flushSync();
  expect(target.querySelector("[data-status-sftp]")).not.toBeNull();
});

test("the panel starts read only for the open sessions' devices, then shows the login and host keys of the start", async () => {
  const shell = fakeShell();
  shell.answer("sftp_offer", () => OFFER);
  shell.answer("sftp_start", (args) =>
    running({ folder: String(args.folder) }),
  );
  shown = mount(SftpPanel, { target, props: { onclose: () => {} } });
  await settle();

  expect(
    target.querySelector<HTMLSelectElement>("[name=sftp-address]")!.value,
  ).toBe("192.0.2.10");
  expect(
    target.querySelector<HTMLInputElement>("[name=sftp-port]")!.value,
  ).toBe("22");
  expect(target.querySelector("[data-sftp-devices]")?.textContent).toContain(
    "192.0.2.1",
  );
  expect(
    target
      .querySelector("[data-sftp-not-answered]")
      ?.textContent?.replace(/\s+/g, " "),
  ).toContain("10.9.9.9 (through a jump host)");
  expect(
    target.querySelector<HTMLInputElement>("[name=sftp-any-address]")!.checked,
  ).toBe(false);
  expect(
    target.querySelector<HTMLInputElement>("[name=sftp-allow-write]")!.checked,
  ).toBe(false);
  // Nothing in the form asks for a login or a key: they are made per start.
  expect(target.querySelector("input[type=password]")).toBeNull();

  // No folder: not started.
  target.querySelector<HTMLButtonElement>("[data-sftp-start]")!.click();
  await settle();
  expect(target.querySelector("[data-sftp-error]")?.textContent).toContain(
    "folder",
  );
  expect(shell.called("sftp_start")).toHaveLength(0);

  const folder = target.querySelector<HTMLInputElement>("[name=sftp-folder]")!;
  folder.value = "C:\\images";
  folder.dispatchEvent(new Event("input"));
  const also = target.querySelector<HTMLInputElement>("[name=sftp-also]")!;
  also.value = "10.9.9.9";
  also.dispatchEvent(new Event("input"));
  target.querySelector<HTMLButtonElement>("[data-sftp-start]")!.click();
  await settle();

  expect(shell.called("sftp_start")[0].args).toEqual({
    folder: "C:\\images",
    address: "192.0.2.10",
    port: 22,
    minutes: 30,
    allowWrite: false,
    anyAddress: false,
    also: ["10.9.9.9"],
  });
  expect(target.querySelector("[data-sftp-form]")).toBeNull();
  expect(
    target.querySelector<HTMLElement>("[data-sftp-running]")?.dataset
      .sftpRunning,
  ).toBe("192.0.2.10:22");
  expect(target.querySelector("[data-sftp-username]")?.textContent).toBe(
    "kq7mzr2a",
  );
  expect(target.querySelector("[data-sftp-password]")?.textContent).toBe(
    "h3nw8tq4zx2c9vbe",
  );
  expect(
    target.querySelector('[data-sftp-host-key="ssh-ed25519"]')?.textContent,
  ).toBe("SHA256:abc");
  expect(target.querySelector("[data-sftp-example]")?.textContent).toBe(
    "sftp://kq7mzr2a@192.0.2.10/file.bin",
  );
  expect(target.querySelector("[data-sftp-peers]")?.textContent).toContain(
    "192.0.2.1",
  );
  expect(target.textContent).toContain("read only");
});

test("the panel refuses a time limit past the longest and a port out of range", async () => {
  const shell = fakeShell();
  shell.answer("sftp_offer", () => OFFER);
  shown = mount(SftpPanel, { target, props: { onclose: () => {} } });
  await settle();

  const folder = target.querySelector<HTMLInputElement>("[name=sftp-folder]")!;
  folder.value = "/srv/sftp";
  folder.dispatchEvent(new Event("input"));
  const minutes = target.querySelector<HTMLInputElement>(
    "[name=sftp-minutes]",
  )!;
  minutes.value = "121";
  minutes.dispatchEvent(new Event("input"));
  target.querySelector<HTMLButtonElement>("[data-sftp-start]")!.click();
  await settle();
  expect(target.querySelector("[data-sftp-error]")?.textContent).toContain(
    "1 to 120 minutes",
  );

  minutes.value = "10";
  minutes.dispatchEvent(new Event("input"));
  const port = target.querySelector<HTMLInputElement>("[name=sftp-port]")!;
  port.value = "70000";
  port.dispatchEvent(new Event("input"));
  target.querySelector<HTMLButtonElement>("[data-sftp-start]")!.click();
  await settle();
  expect(target.querySelector("[data-sftp-error]")?.textContent).toContain(
    "1 to 65535",
  );
  expect(shell.called("sftp_start")).toHaveLength(0);
});

test("the panel says why the server would not start", async () => {
  const shell = fakeShell();
  shell.answer("sftp_offer", () => OFFER);
  shell.answer("sftp_start", () => {
    throw "192.0.2.10:22 cannot be listened on: port 22 is in use by another program (an SSH server of this computer?)";
  });
  shown = mount(SftpPanel, { target, props: { onclose: () => {} } });
  await settle();
  const folder = target.querySelector<HTMLInputElement>("[name=sftp-folder]")!;
  folder.value = "C:\\images";
  folder.dispatchEvent(new Event("input"));
  target.querySelector<HTMLButtonElement>("[data-sftp-start]")!.click();
  await settle();
  expect(target.querySelector("[data-sftp-error]")?.textContent).toContain(
    "port 22 is in use",
  );
  expect(target.querySelector("[data-sftp-form]")).not.toBeNull();
});

test("the panel shows the log newest first, with logins and listings, and what ended the server", async () => {
  const shell = fakeShell();
  shell.answer("sftp_offer", () => OFFER);
  shell.answer("sftp_status", () =>
    running({
      ended: "stopped",
      log: [
        {
          id: 1,
          at: Date.now(),
          peer: "192.0.2.1:50000",
          operation: "login",
          file: "kq7mzr2a",
          outcome: { state: "loggedIn" },
        },
        {
          id: 2,
          at: Date.now(),
          peer: "192.0.2.1:50000",
          operation: "list",
          file: "/",
          outcome: { state: "listed", entries: 3, cut: false },
        },
        {
          id: 3,
          at: Date.now(),
          peer: "192.0.2.1:50000",
          operation: "fetch",
          file: "/c2900.bin",
          outcome: { state: "sent", bytes: 2048 },
        },
        {
          id: 4,
          at: Date.now(),
          peer: "192.0.2.1:50000",
          operation: "other",
          file: "/../secret",
          outcome: { state: "refused", reason: "outside the folder" },
        },
      ],
    }),
  );
  shown = mount(SftpPanel, { target, props: { onclose: () => {} } });
  await settle();

  expect(target.querySelector("[data-sftp-form]")).not.toBeNull();
  expect(
    target.querySelector<HTMLElement>("[data-sftp-ended]")?.dataset.sftpEnded,
  ).toBe("stopped");
  const rows = [...target.querySelectorAll<HTMLElement>("[data-sftp-log-row]")];
  expect(rows.map((row) => row.dataset.sftpLogRow)).toEqual([
    "/../secret",
    "/c2900.bin",
    "/",
    "kq7mzr2a",
  ]);
  expect(rows[0].dataset.sftpOutcome).toBe("refused");
  expect(rows[0].textContent).toContain("Refused: outside the folder");
  expect(rows[1].textContent).toContain("Sent, 2.0 KB");
  expect(rows[2].textContent).toContain("Listed, 3 entries");
  expect(rows[3].textContent).toContain("Logged in");
  // A stopped server's login is not shown any more.
  expect(target.querySelector("[data-sftp-password]")).toBeNull();
});
