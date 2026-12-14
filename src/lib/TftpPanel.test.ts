// The TFTP server in the window (#137): the status line shows it for as
// long as it listens, with a Stop button; the panel starts it with the
// address facing an open session's device and the open sessions' devices
// only by default, and shows the log of every request.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import StatusLine from "./StatusLine.svelte";
import TftpPanel from "./TftpPanel.svelte";
import { tftp, type TftpOffer, type TftpStatus } from "./tftp.svelte";
import { fakeShell, settle } from "../test/shell";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  target = document.createElement("div");
  document.body.append(target);
  tftp.status = null;
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
});

function running(overrides: Partial<TftpStatus> = {}): TftpStatus {
  const now = Date.now();
  return {
    address: "192.0.2.10:69",
    folder: "C:\\images",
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
    transfers: 0,
    dropped: 0,
    notAllowed: 0,
    log: [],
    ...overrides,
  };
}

const OFFER: TftpOffer = {
  addresses: [
    { address: "198.51.100.5", interface: "Wi-Fi", facesADevice: false },
    { address: "192.0.2.10", interface: "Ethernet", facesADevice: true },
    { address: "127.0.0.1", interface: "Loopback", facesADevice: false },
  ],
  suggested: "192.0.2.10",
  devices: [
    { host: "192.0.2.1", reach: { kind: "direct", address: "192.0.2.1" } },
  ],
  port: 69,
  minutes: 30,
  maxMinutes: 120,
  maxUpload: 64 * 1024 * 1024,
  maxTotalUpload: 1024 * 1024 * 1024,
  maxUploadFiles: 200,
};

test("the status line shows a listening server with the time it has left, and stops it", async () => {
  let status: TftpStatus | null = running();
  const shell = fakeShell();
  shell.answer("tftp_status", () => status);
  shell.answer("tftp_stop", () => {
    status = { ...running(), ended: "stopped" };
    return status;
  });
  let opened = 0;
  shown = mount(StatusLine, {
    target,
    props: { vault: null, session: null, ontftp: () => opened++ },
  });
  await settle();

  const item = target.querySelector<HTMLElement>("[data-status-tftp]");
  expect(item?.dataset.statusTftp).toBe("192.0.2.10:69");
  expect(item?.textContent).toContain("TFTP 192.0.2.10:69 · 30 min");
  item!.click();
  expect(opened).toBe(1);

  target.querySelector<HTMLButtonElement>("[data-tftp-stop]")!.click();
  await settle();
  expect(shell.called("tftp_stop")).toHaveLength(1);
  expect(target.querySelector("[data-status-tftp]")).toBeNull();
  expect(target.querySelector("[data-tftp-stop]")).toBeNull();
});

test("a server that is not listening is not in the status line", async () => {
  fakeShell();
  tftp.status = running({ ended: "timeUp" });
  shown = mount(StatusLine, { target, props: { vault: null, session: null } });
  await settle();
  expect(target.querySelector("[data-status-tftp]")).toBeNull();

  tftp.status = running({ stopsAt: Date.now() + 20_000 });
  flushSync();
  expect(target.querySelector("[data-status-tftp]")?.textContent).toContain(
    "under a minute",
  );
});

test("the panel offers the address facing a device and starts for the open sessions' devices, read only", async () => {
  const shell = fakeShell();
  shell.answer("tftp_offer", () => OFFER);
  shell.answer("tftp_start", (args) =>
    running({ folder: String(args.folder) }),
  );
  shown = mount(TftpPanel, { target, props: { onclose: () => {} } });
  await settle();

  const select = target.querySelector<HTMLSelectElement>(
    "[name=tftp-address]",
  )!;
  expect(select.value).toBe("192.0.2.10");
  expect(
    [...select.options].find((o) => o.value === "192.0.2.10")?.textContent,
  ).toContain("faces a device");
  expect(target.querySelector("[data-tftp-devices]")?.textContent).toContain(
    "192.0.2.1",
  );
  const any = target.querySelector<HTMLInputElement>(
    "[name=tftp-any-address]",
  )!;
  const write = target.querySelector<HTMLInputElement>(
    "[name=tftp-allow-write]",
  )!;
  expect(any.checked).toBe(false);
  expect(write.checked).toBe(false);
  expect(
    target
      .querySelector("[data-tftp-upload-limits]")
      ?.textContent?.replace(/\s+/g, " "),
  ).toMatch(/64\.0 MB each, 1\.0 GB and 200 files in all/);

  // No folder: not started.
  target.querySelector<HTMLButtonElement>("[data-tftp-start]")!.click();
  await settle();
  expect(target.querySelector("[data-tftp-error]")?.textContent).toContain(
    "folder",
  );
  expect(shell.called("tftp_start")).toHaveLength(0);

  const folder = target.querySelector<HTMLInputElement>("[name=tftp-folder]")!;
  folder.value = "C:\\images";
  folder.dispatchEvent(new Event("input"));
  target.querySelector<HTMLButtonElement>("[data-tftp-start]")!.click();
  await settle();

  expect(shell.called("tftp_start")[0].args).toEqual({
    folder: "C:\\images",
    address: "192.0.2.10",
    port: 69,
    minutes: 30,
    allowWrite: false,
    anyAddress: false,
    also: [],
  });
  expect(target.querySelector("[data-tftp-form]")).toBeNull();
  expect(
    target.querySelector<HTMLElement>("[data-tftp-running]")?.dataset
      .tftpRunning,
  ).toBe("192.0.2.10:69");
  expect(target.querySelector("[data-tftp-peers]")?.textContent).toContain(
    "192.0.2.1",
  );
});

test("a device reached through a jump host or a proxy is said not answered, and a typed address is sent (#352)", async () => {
  const shell = fakeShell();
  shell.answer("tftp_offer", () => ({
    ...OFFER,
    devices: [
      { host: "r1", reach: { kind: "direct", address: "192.0.2.1" } },
      { host: "10.9.9.9", reach: { kind: "jumpHost" } },
      { host: "far.example", reach: { kind: "proxy" } },
    ],
  }));
  shell.answer("tftp_start", () => running());
  shown = mount(TftpPanel, { target, props: { onclose: () => {} } });
  await settle();

  const devices = target
    .querySelector("[data-tftp-devices]")
    ?.textContent?.replace(/\s+/g, " ");
  expect(devices).toContain("r1 (192.0.2.1)");
  expect(devices).not.toContain("10.9.9.9");
  const not = target
    .querySelector("[data-tftp-not-answered]")
    ?.textContent?.replace(/\s+/g, " ");
  expect(not).toContain("10.9.9.9 (through a jump host)");
  expect(not).toContain("far.example (through a proxy)");

  const folder = target.querySelector<HTMLInputElement>("[name=tftp-folder]")!;
  folder.value = "C:\\images";
  folder.dispatchEvent(new Event("input"));
  const also = target.querySelector<HTMLInputElement>("[name=tftp-also]")!;
  also.value = " 10.9.9.9,  2001:db8::1 ";
  also.dispatchEvent(new Event("input"));
  target.querySelector<HTMLButtonElement>("[data-tftp-start]")!.click();
  await settle();
  expect(shell.called("tftp_start")[0].args).toMatchObject({
    anyAddress: false,
    also: ["10.9.9.9", "2001:db8::1"],
  });
});

test("the panel refuses a time limit past the longest and warns of loopback", async () => {
  const shell = fakeShell();
  shell.answer("tftp_offer", () => OFFER);
  shown = mount(TftpPanel, { target, props: { onclose: () => {} } });
  await settle();

  const select = target.querySelector<HTMLSelectElement>(
    "[name=tftp-address]",
  )!;
  select.value = "127.0.0.1";
  select.dispatchEvent(new Event("change"));
  flushSync();
  expect(target.querySelector("[data-tftp-loopback]")).not.toBeNull();

  const folder = target.querySelector<HTMLInputElement>("[name=tftp-folder]")!;
  folder.value = "/srv/tftp";
  folder.dispatchEvent(new Event("input"));
  const minutes = target.querySelector<HTMLInputElement>(
    "[name=tftp-minutes]",
  )!;
  minutes.value = "121";
  minutes.dispatchEvent(new Event("input"));
  target.querySelector<HTMLButtonElement>("[data-tftp-start]")!.click();
  await settle();

  expect(target.querySelector("[data-tftp-error]")?.textContent).toContain(
    "1 to 120 minutes",
  );
  expect(shell.called("tftp_start")).toHaveLength(0);
});

test("the panel shows every request of the log, newest first, and what ended the server", async () => {
  const shell = fakeShell();
  shell.answer("tftp_offer", () => OFFER);
  shell.answer("tftp_status", () =>
    running({
      ended: "timeUp",
      log: [
        {
          id: 1,
          at: Date.now(),
          peer: "192.0.2.1:50000",
          operation: "read",
          file: "c2900.bin",
          outcome: { state: "sent", bytes: 2048 },
        },
        {
          id: 2,
          at: Date.now(),
          peer: "203.0.113.9:4000",
          operation: "read",
          file: "../secret",
          outcome: {
            state: "refused",
            reason: "address not allowed (no reply sent)",
          },
        },
      ],
    }),
  );
  shown = mount(TftpPanel, { target, props: { onclose: () => {} } });
  await settle();

  // Stopped: the form is back, the last log stays.
  expect(target.querySelector("[data-tftp-form]")).not.toBeNull();
  expect(
    target.querySelector<HTMLElement>("[data-tftp-ended]")?.dataset.tftpEnded,
  ).toBe("timeUp");
  const rows = [...target.querySelectorAll<HTMLElement>("[data-tftp-log-row]")];
  expect(rows.map((row) => row.dataset.tftpLogRow)).toEqual([
    "../secret",
    "c2900.bin",
  ]);
  expect(rows[0].dataset.tftpOutcome).toBe("refused");
  expect(rows[0].textContent).toContain("address not allowed");
  expect(rows[1].textContent).toContain("Sent, 2.0 KB");
});
