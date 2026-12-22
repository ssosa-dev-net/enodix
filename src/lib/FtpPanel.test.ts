// The FTP server in the window (#137): the status line shows it for as
// long as it listens, with a Stop button; the panel says that FTP is not
// encrypted, starts it read only for the open sessions' devices by
// default, shows the login of that start and the passive ports, and in the
// log what an ASCII transfer may do to an image. The form, shared with the
// SFTP panel, is tested in `SftpPanel.test.ts`.

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import FtpPanel from "./FtpPanel.svelte";
import StatusLine from "./StatusLine.svelte";
import { ftp, type FtpOffer, type FtpStatus } from "./ftp.svelte";
import { sftp } from "./sftp.svelte";
import { tftp } from "./tftp.svelte";
import { fakeShell, settle } from "../test/shell";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  target = document.createElement("div");
  document.body.append(target);
  ftp.status = null;
  sftp.status = null;
  tftp.status = null;
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
});

function running(overrides: Partial<FtpStatus> = {}): FtpStatus {
  const now = Date.now();
  return {
    address: "192.0.2.10:21",
    passivePorts: { first: 28021, last: 28036 },
    folder: "C:\\images",
    username: "kq7mzr2a",
    password: "h3nw8tq4zx2c9vbe",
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
    strangers: 0,
    failedLogins: 0,
    barred: [],
    log: [],
    ...overrides,
  };
}

const OFFER: FtpOffer = {
  addresses: [
    { address: "192.0.2.10", interface: "Ethernet", facesADevice: true },
    { address: "127.0.0.1", interface: "Loopback", facesADevice: false },
  ],
  suggested: "192.0.2.10",
  devices: [
    { host: "192.0.2.1", reach: { kind: "direct", address: "192.0.2.1" } },
  ],
  port: 21,
  passivePorts: { first: 28021, last: 28036 },
  minutes: 30,
  maxMinutes: 120,
  maxUpload: 64 * 1024 * 1024,
  maxTotalUpload: 1024 * 1024 * 1024,
  maxUploadFiles: 200,
};

test("the status line shows a listening FTP server, opens its panel and stops it", async () => {
  let status: FtpStatus | null = running();
  const shell = fakeShell();
  shell.answer("ftp_status", () => status);
  shell.answer("ftp_stop", () => {
    status = { ...running(), ended: "stopped" };
    return status;
  });
  let opened = 0;
  shown = mount(StatusLine, {
    target,
    props: { vault: null, session: null, onftp: () => opened++ },
  });
  await settle();

  const item = target.querySelector<HTMLElement>("[data-status-ftp]");
  expect(item?.dataset.statusFtp).toBe("192.0.2.10:21");
  expect(item?.textContent).toContain("FTP 192.0.2.10:21 · 30 min");
  expect(target.querySelector("[data-status-sftp]")).toBeNull();
  item!.click();
  expect(opened).toBe(1);

  target.querySelector<HTMLButtonElement>("[data-ftp-stop]")!.click();
  await settle();
  expect(shell.called("ftp_stop")).toHaveLength(1);
  expect(target.querySelector("[data-status-ftp]")).toBeNull();
});

test("the panel says FTP is not encrypted, starts read only for the open sessions' devices, then shows the login and the passive ports", async () => {
  const shell = fakeShell();
  shell.answer("ftp_offer", () => OFFER);
  shell.answer("ftp_start", (args) =>
    running({ folder: String(args.folder), strangers: 2 }),
  );
  shown = mount(FtpPanel, { target, props: { onclose: () => {} } });
  await settle();

  const warning = () => target.querySelector("[data-ftp-warning]")?.textContent;
  expect(warning()).toContain("not encrypted");
  expect(target.querySelector<HTMLInputElement>("[name=ftp-port]")!.value).toBe(
    "21",
  );
  for (const name of ["ftp-any-address", "ftp-allow-write"])
    expect(
      target.querySelector<HTMLInputElement>(`[name=${name}]`)!.checked,
    ).toBe(false);

  const folder = target.querySelector<HTMLInputElement>("[name=ftp-folder]")!;
  folder.value = "C:\\images";
  folder.dispatchEvent(new Event("input"));
  target.querySelector<HTMLButtonElement>("[data-ftp-start]")!.click();
  await settle();

  expect(shell.called("ftp_start")[0].args).toEqual({
    folder: "C:\\images",
    address: "192.0.2.10",
    port: 21,
    minutes: 30,
    allowWrite: false,
    anyAddress: false,
    also: [],
  });
  const text = (what: string) =>
    target.querySelector(`[data-ftp-${what}]`)?.textContent;
  expect(warning()).toContain("not encrypted");
  expect(text("username")).toBe("kq7mzr2a");
  expect(text("password")).toBe("h3nw8tq4zx2c9vbe");
  expect(text("passive-ports")).toBe("28021-28036");
  expect(text("example")).toBe(
    "ftp://kq7mzr2a:h3nw8tq4zx2c9vbe@192.0.2.10/file.bin",
  );
  expect(target.textContent).toContain(
    "2 data connections from other addresses, closed",
  );
});

test("the log says what a transfer in ASCII mode may do to an image", async () => {
  const line = {
    at: Date.now(),
    peer: "192.0.2.1:50000",
    operation: "fetch" as const,
    outcome: { state: "sent" as const, bytes: 2048 },
  };
  const shell = fakeShell();
  shell.answer("ftp_offer", () => OFFER);
  shell.answer("ftp_status", () =>
    running({
      ended: "stopped",
      log: [
        { ...line, id: 1, file: "/binary.bin", ascii: false },
        { ...line, id: 2, file: "/ascii.bin", ascii: true },
      ],
    }),
  );
  shown = mount(FtpPanel, { target, props: { onclose: () => {} } });
  await settle();

  const row = (file: string) =>
    target.querySelector(`[data-ftp-log-row="${file}"]`)?.textContent;
  expect(row("/ascii.bin")).toContain("Sent, 2.0 KB. In ASCII mode");
  expect(row("/ascii.bin")).toContain("damages an image");
  expect(row("/binary.bin")).toContain("Sent, 2.0 KB");
  expect(row("/binary.bin")).not.toContain("ASCII");
  // A stopped server's login is not shown any more.
  expect(target.querySelector("[data-ftp-password]")).toBeNull();
});
