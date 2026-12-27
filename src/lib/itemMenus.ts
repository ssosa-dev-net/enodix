// What can be done with a host, a folder or several hosts, as every menu on
// them offers it (#705): the host list's and the details sheet's are the
// same lists, in the same order. What is used daily stands in the menu; the
// other jobs and the imports are one step behind "More jobs" and "Import".

import type { MenuEntry, MenuGroup, MenuItem } from "./Menu.svelte";
import {
  editSettingOf,
  inventory,
  jobTargetLabel,
  move,
  moveHostsOf,
  newFolder,
  newHost,
  openBackup,
  openConfigHistory,
  openCsvImport,
  openEnrich,
  openFetchFile,
  openFiles,
  openForwards,
  openJob,
  openNeighbourSearch,
  openNornirImport,
  openScript,
  openSendFile,
  openSessionImport,
  openSshConfigImport,
  remove,
  removeHostsOf,
  rename,
  select,
  workspaceHere,
  type Item,
} from "./inventory.svelte";
import type { JobTarget } from "./jobs";
import { openTool } from "./probes.svelte";
import { openHostEditor } from "./views";
import { otherWays, ownWayBlocked, PROTOCOL_NAMES } from "./ways";
import {
  openLogFolder,
  type EffectiveSettings,
  type Protocol,
} from "./workspace";

const LINE = { separator: true } as const;

/** An entry that cannot be used now says why, in place of its tooltip. */
function unless(blocked: string | null): Partial<MenuItem> {
  return blocked === null ? {} : { disabled: true, title: blocked };
}

/** The jobs on `target`: the two of every day, and the others behind one
 * entry. `one`: it is a single host. */
function jobs(target: JobTarget, label: string, one = false): MenuEntry[] {
  return [
    {
      id: "run-snippet",
      label: "Run snippet…",
      title: "Run a saved snippet as a job, without a terminal",
      run: () => openJob(target, label),
    },
    {
      id: "back-up",
      label: one ? "Back up config" : "Back up configs",
      title: "Fetch the configuration, and keep it if it changed",
      run: () => openBackup(target, label),
    },
    moreJobs(target, label, one),
  ];
}

/** The jobs that are not of every day. */
export function moreJobs(
  target: JobTarget,
  label: string,
  one = false,
): MenuGroup {
  return {
    id: "more-jobs",
    label: "More jobs",
    entries: [
      {
        id: "run-script",
        label: "Run script…",
        title: "Run a Python script of the workspace, as a job",
        run: () => openScript(target, label),
      },
      {
        id: "send-file",
        label: "Send file…",
        title: "Send a file from this computer, as a job",
        run: () => openSendFile(target, label),
      },
      {
        id: "fetch-file",
        label: "Fetch file…",
        title: "Fetch a named file into a folder on this computer, as a job",
        run: () => openFetchFile(target, label),
      },
      // A saved filter's hosts are not asked about themselves.
      ...(target.kind === "filter"
        ? []
        : [
            {
              id: "enrich",
              label: one ? "Fill in from device…" : "Fill in from devices…",
              title:
                "Ask for the vendor, model, serial number and OS version (NAPALM), then review what to fill in",
              run: () => openEnrich(target, label),
            },
            {
              id: "neighbours",
              label: "Find neighbours…",
              title:
                "Ask what is connected to the ports, over LLDP and CDP; the workspace stays as it is",
              run: () => openNeighbourSearch(target, label),
            },
          ]),
    ],
  };
}

/** Every kind of job, for one that is started from the Jobs view. */
export function newJobEntries(target: JobTarget, label: string): MenuEntry[] {
  return jobs(target, label).flatMap((entry) =>
    "entries" in entry ? [LINE, ...entry.entries] : entry,
  );
}

/** What hosts can come from, into the folder `into` gives. */
export function importEntries(into: () => string): MenuItem[] {
  return [
    {
      id: "import-csv",
      label: "CSV…",
      run: () => openCsvImport(into()),
    },
    {
      id: "import-nornir",
      label: "Nornir inventory…",
      run: () => openNornirImport(into()),
    },
    {
      id: "import-ssh-config",
      label: "SSH config…",
      title: "An OpenSSH config file (~/.ssh/config)",
      run: () => openSshConfigImport(into()),
    },
    {
      id: "import-securecrt",
      label: "SecureCRT…",
      title: "An export or a Sessions folder",
      run: () => openSessionImport("securecrt", into()),
    },
    {
      id: "import-mobaxterm",
      label: "MobaXterm…",
      title: "An export or MobaXterm.ini",
      run: () => openSessionImport("mobaxterm", into()),
    },
    {
      id: "import-putty",
      label: "PuTTY or KiTTY…",
      run: () => openSessionImport("putty", into()),
    },
  ];
}

/** A host's menu. `settings`: once the core gave them, for its ways in.
 * `connect`: in the list; the sheet has buttons for it. `logs`: in the
 * sheet only. `edit`: false in the host's own editor. */
export function hostEntries(
  host: { id: string; name: string },
  settings: EffectiveSettings | null,
  {
    connect,
    logs = false,
    edit = true,
  }: {
    connect?: (protocol?: Protocol) => void;
    logs?: boolean;
    edit?: boolean;
  },
): MenuEntry[] {
  const { id, name } = host;
  const item: Item = { kind: "host", id };
  const target = { kind: "hosts" as const, ids: [id] };
  const workspace = workspaceHere();
  return [
    ...(connect
      ? [
          {
            id: "connect",
            label: "Connect",
            shortcut: "Enter",
            run: () => connect(),
            ...unless(ownWayBlocked(id, settings)),
          },
          ...otherWays(id, settings).map((way) => ({
            id: `connect-${way.protocol}`,
            label: `Connect by ${PROTOCOL_NAMES[way.protocol]}`,
            run: () => connect(way.protocol),
            ...unless(way.blocked),
          })),
        ]
      : []),
    // Over SSH: SSH hosts only (#103, #126).
    ...(settings?.protocol.value === "ssh"
      ? [
          {
            id: "files",
            label: "Files",
            title: "Browse this host's files over SFTP, in a tab",
            run: () => openFiles(id),
          },
          {
            id: "port-forwards",
            label: "Port forwards",
            title: "In a tab, without a terminal",
            run: () => openForwards(id),
          },
        ]
      : []),
    LINE,
    ...jobs(target, name, true),
    {
      id: "config-history",
      label: "Config history",
      title: "Earlier versions of its configuration, kept by config backups",
      run: () => openConfigHistory(id),
    },
    ...(logs
      ? [
          {
            id: "session-logs",
            label: "Session logs",
            title: "Show this host's session logs in the file manager",
            run: () =>
              void openLogFolder(workspace, id).catch(
                (error) => (inventory.editError = String(error)),
              ),
          },
        ]
      : []),
    // From this computer, whatever the host's protocol (#685).
    {
      id: "ping",
      label: "Ping",
      title: "From this computer, in a tab",
      run: () => openTool("ping", id),
    },
    {
      id: "traceroute",
      label: "Traceroute",
      title: "From this computer, in a tab",
      run: () => openTool("trace", id),
    },
    LINE,
    ...(edit
      ? [
          {
            id: "edit",
            label: "Edit…",
            shortcut: "Ctrl+Shift+E",
            title: "Every field, in a tab beside the terminals",
            run: () => {
              select(item);
              openHostEditor();
            },
          },
        ]
      : []),
    { id: "move", label: "Move…", run: () => move(item) },
    { id: "delete", label: "Delete…", danger: true, run: () => remove(item) },
  ].filter(
    // No line before the first entry.
    (entry, index) => index > 0 || !("separator" in entry),
  );
}

/** A folder's menu; `path` "" is the whole workspace, whose name and place
 * are not changed here. `connect` and `details`: in the list only. */
export function folderEntries(
  folder: { path: string; name: string },
  { connect, details }: { connect?: () => void; details?: () => void },
): MenuEntry[] {
  const { path, name } = folder;
  const item: Item = { kind: "folder", path };
  const root = path === "";
  const list: MenuEntry[] = [];
  if (connect) {
    list.push(
      { id: "connect-all", label: "Connect to all hosts", run: connect },
      LINE,
    );
  }
  list.push(
    { id: "new-host", label: "New host…", run: () => newHost(path) },
    { id: "new-folder", label: "New folder…", run: () => newFolder(path) },
    { id: "import", label: "Import", entries: importEntries(() => path) },
    LINE,
    ...jobs({ kind: "folder", path }, name),
    LINE,
  );
  if (details) {
    list.push({
      id: "details",
      label: root ? "Workspace settings" : "Folder settings",
      title: "What every host in it inherits",
      run: details,
    });
  }
  if (!root) {
    list.push(
      {
        id: "rename",
        label: "Rename…",
        shortcut: "F2",
        run: () => rename(item),
      },
      { id: "move", label: "Move…", run: () => move(item) },
      {
        id: "delete",
        label: "Delete…",
        danger: true,
        run: () => remove(item),
      },
    );
  }
  // The sheet of the whole workspace has nothing after its last line.
  if (list.at(-1) === LINE) list.pop();
  return list;
}

/** The menu of several hosts selected: connecting to each (#147), the
 * jobs, each on exactly those hosts (#110), and changing, moving and
 * deleting them (#147). */
export function severalEntries(
  ids: string[],
  connect: () => void,
): MenuEntry[] {
  const target = { kind: "hosts" as const, ids };
  return [
    { id: "connect-all", label: "Connect", run: connect },
    LINE,
    ...jobs(target, jobTargetLabel(target)),
    LINE,
    {
      id: "edit-setting",
      label: "Edit setting…",
      title: "Write one setting to each of them",
      run: () => editSettingOf(ids),
    },
    { id: "move", label: "Move…", run: () => moveHostsOf(ids) },
    {
      id: "delete",
      label: "Delete…",
      danger: true,
      run: () => removeHostsOf(ids),
    },
  ];
}

/** A saved filter's "…": the jobs that have no button beside it, on the
 * hosts it shows. */
export function filterEntries(
  name: string,
  hosts: number,
  removeFilter: () => void,
): MenuEntry[] {
  const target = { kind: "filter" as const, name };
  const more = moreJobs(target, `the hosts of ${name}`);
  return [
    ...more.entries.map((entry) =>
      "separator" in entry
        ? entry
        : {
            ...entry,
            ...unless(hosts > 0 ? null : "The filter shows no host"),
          },
    ),
    LINE,
    {
      id: "delete-filter",
      label: "Delete filter…",
      title: "Delete this saved filter from the workspace",
      danger: true,
      run: removeFilter,
    },
  ];
}
