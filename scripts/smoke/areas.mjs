// The areas of the end-to-end smoke test (scripts/smoke.mjs), in the order a
// whole run takes them. A new area goes in here; a new step in an area needs
// nothing here.
//
//   name    what SMOKE_ONLY calls it: the function's own name
//   group   which of CI's jobs runs it; the groups run side by side
//   start   the state it starts from (start.mjs): "launched", "workspace"
//           (the smoke workspace open, no session), "session" (a quick
//           connection open too, the Lab folder unfolded) or "three sessions"
//   leaves  the state it leaves, where that is further than its start
//   needs   the areas before it whose hosts, logins or sessions it uses: a
//           run of this area alone runs them first
//   run     given what `pageTools` offers, and what earlier areas left there
//
// Pull requests run the groups side by side, `main` the whole row: there an
// area meets what every area before it left. The Lab folder, say, is gone
// after `editInventory`: an area's own hosts go at the top of the workspace.
//
// `npm run smoke:alone` runs each by itself, which is how a missing `needs`
// shows; CI does so every night.

import { configurationChecks } from "./checks.mjs";
import { resultTables } from "./tables.mjs";
import { fileJob, fileTransfers, filesTab } from "./files.mjs";
import { firstWindow, updateCheck } from "./first-window.mjs";
import {
  ansibleImport,
  csvImport,
  exportHosts,
  mobaXtermImport,
  nornirImport,
  puttyImport,
  secureCrtImport,
  sshConfigImport,
} from "./imports.mjs";
import {
  editInventory,
  hostEditorForwards,
  hostSelection,
  liveReload,
  searchAndFilter,
  workspaces,
} from "./inventory.mjs";
import { jobs, neighbours, savedJobs, twoPreflights } from "./jobs.mjs";
import {
  agentAndKeyboardInteractive,
  credentialProfiles,
  legacyCrypto,
  organisationPolicy,
  quickConnectModes,
} from "./logins.mjs";
import {
  enrichment,
  pythonBridge,
  pythonSetup,
  scriptDrivesASession,
  scriptJobWithoutPython,
} from "./python.mjs";
import { restart } from "./restart.mjs";
import { screensOf080 } from "./screens-of-080.mjs";
import { ftpServer, sftpServer, tftpServer } from "./servers.mjs";
import { networkTools } from "./tools.mjs";
import {
  closingSessionWindows,
  crashedSessionWindow,
  hungSessionWindow,
  keptSessionWindows,
  quittingWithLiveSessions,
  reconnectInSessionWindow,
  safetyInSessionWindows,
  sessionWindows,
  severalInAWindow,
  systemSshFromSessionWindow,
  tabsDraggedBetweenWindows,
} from "./session-windows.mjs";
import { hostSession, quickConnections, serial, telnet } from "./sessions.mjs";
import { keptLayouts, multiSend, sidePanels, tabsAndPanes } from "./tabs.mjs";
import {
  highlighting,
  pasteSafety,
  snippets,
  terminalComforts,
  terminalKeys,
  webLinks,
} from "./terminal.mjs";
import { vault } from "./vault.mjs";
import { pageTools } from "./helpers.mjs";

export const AREAS = [
  {
    name: "firstWindow",
    group: "logins",
    start: "launched",
    leaves: "workspace",
    run: firstWindow,
  },
  {
    name: "updateCheck",
    group: "logins",
    start: "workspace",
    run: updateCheck,
  },
  {
    name: "quickConnections",
    group: "logins",
    start: "workspace",
    leaves: "session",
    run: quickConnections,
  },
  {
    name: "hostSession",
    group: "logins",
    start: "session",
    needs: ["quickConnections"],
    run: hostSession,
  },
  {
    name: "searchAndFilter",
    group: "logins",
    start: "session",
    run: searchAndFilter,
  },
  { name: "liveReload", group: "logins", start: "session", run: liveReload },
  {
    name: "credentialProfiles",
    group: "logins",
    start: "session",
    run: credentialProfiles,
  },
  {
    name: "agentAndKeyboardInteractive",
    group: "logins",
    start: "session",
    needs: ["credentialProfiles"],
    run: agentAndKeyboardInteractive,
  },
  {
    name: "quickConnectModes",
    group: "logins",
    start: "session",
    needs: ["agentAndKeyboardInteractive"],
    run: quickConnectModes,
  },
  {
    name: "legacyCrypto",
    group: "logins",
    start: "session",
    run: legacyCrypto,
  },
  {
    name: "organisationPolicy",
    group: "logins",
    start: "session",
    run: organisationPolicy,
  },
  {
    name: "screensOf080",
    group: "logins",
    start: "session",
    needs: ["agentAndKeyboardInteractive"],
    run: screensOf080,
  },
  {
    name: "telnet",
    group: "logins",
    start: "session",
    needs: ["credentialProfiles"],
    run: telnet,
  },
  { name: "serial", group: "logins", start: "session", run: serial },
  {
    name: "editInventory",
    group: "logins",
    start: "session",
    run: editInventory,
  },
  {
    name: "hostEditorForwards",
    group: "logins",
    start: "session",
    run: hostEditorForwards,
  },
  {
    name: "tabsAndPanes",
    group: "terminals",
    start: "session",
    run: tabsAndPanes,
  },
  {
    name: "multiSend",
    group: "terminals",
    start: "session",
    leaves: "three sessions",
    needs: ["tabsAndPanes"],
    run: multiSend,
  },
  {
    name: "sessionWindows",
    group: "terminals",
    start: "three sessions",
    run: sessionWindows,
  },
  {
    name: "severalInAWindow",
    group: "terminals",
    start: "three sessions",
    run: (context) =>
      severalInAWindow({
        ...context,
        // Numbered on from the three that sessionWindows opens.
        windows: context.ran.has("sessionWindows") ? [4, 5] : [1, 2],
      }),
  },
  {
    name: "terminalComforts",
    group: "terminals",
    start: "session",
    run: terminalComforts,
  },
  {
    name: "highlighting",
    group: "terminals",
    start: "session",
    needs: ["terminalComforts"],
    run: highlighting,
  },
  { name: "snippets", group: "terminals", start: "session", run: snippets },
  {
    name: "terminalKeys",
    group: "terminals",
    start: "session",
    run: terminalKeys,
  },
  {
    name: "pasteSafety",
    group: "terminals",
    start: "session",
    run: pasteSafety,
  },
  {
    name: "safetyInSessionWindows",
    group: "terminals",
    start: "session",
    needs: ["pasteSafety"],
    run: safetyInSessionWindows,
  },
  {
    name: "closingSessionWindows",
    group: "terminals",
    start: "session",
    needs: ["pasteSafety"],
    run: closingSessionWindows,
  },
  {
    name: "reconnectInSessionWindow",
    group: "terminals",
    start: "session",
    needs: ["pasteSafety"],
    run: reconnectInSessionWindow,
  },
  {
    name: "crashedSessionWindow",
    group: "terminals",
    start: "session",
    needs: ["pasteSafety"],
    run: crashedSessionWindow,
  },
  {
    name: "hungSessionWindow",
    group: "terminals",
    start: "session",
    needs: ["pasteSafety"],
    run: hungSessionWindow,
  },
  {
    name: "tabsDraggedBetweenWindows",
    group: "terminals",
    start: "session",
    needs: ["pasteSafety"],
    run: tabsDraggedBetweenWindows,
  },
  {
    name: "systemSshFromSessionWindow",
    group: "terminals",
    start: "session",
    needs: ["agentAndKeyboardInteractive"],
    run: systemSshFromSessionWindow,
  },
  { name: "webLinks", group: "terminals", start: "session", run: webLinks },
  { name: "csvImport", group: "jobs", start: "session", run: csvImport },
  { name: "exportHosts", group: "jobs", start: "session", run: exportHosts },
  { name: "tftpServer", group: "jobs", start: "session", run: tftpServer },
  { name: "sftpServer", group: "jobs", start: "session", run: sftpServer },
  { name: "ftpServer", group: "jobs", start: "session", run: ftpServer },
  { name: "networkTools", group: "jobs", start: "session", run: networkTools },
  {
    name: "secureCrtImport",
    group: "jobs",
    start: "session",
    run: secureCrtImport,
  },
  {
    name: "mobaXtermImport",
    group: "jobs",
    start: "session",
    run: mobaXtermImport,
  },
  { name: "puttyImport", group: "jobs", start: "session", run: puttyImport },
  {
    name: "sshConfigImport",
    group: "jobs",
    start: "session",
    run: sshConfigImport,
  },
  {
    name: "nornirImport",
    group: "jobs",
    start: "session",
    needs: ["csvImport"],
    run: nornirImport,
  },
  {
    name: "ansibleImport",
    group: "jobs",
    start: "session",
    run: ansibleImport,
  },
  {
    name: "jobs",
    group: "jobs",
    start: "session",
    needs: ["credentialProfiles"],
    run: jobs,
  },
  {
    name: "savedJobs",
    group: "jobs",
    start: "session",
    needs: ["jobs"],
    run: savedJobs,
  },
  {
    name: "twoPreflights",
    group: "jobs",
    start: "session",
    needs: ["jobs"],
    run: twoPreflights,
  },
  {
    name: "neighbours",
    group: "jobs",
    start: "session",
    needs: ["jobs"],
    run: neighbours,
  },
  {
    name: "configurationChecks",
    group: "jobs",
    start: "session",
    needs: ["jobs"],
    run: configurationChecks,
  },
  {
    name: "resultTables",
    group: "jobs",
    start: "session",
    needs: ["jobs"],
    run: resultTables,
  },
  {
    name: "hostSelection",
    group: "jobs",
    start: "session",
    needs: ["jobs"],
    run: hostSelection,
  },
  {
    name: "filesTab",
    group: "jobs",
    start: "session",
    needs: ["credentialProfiles"],
    run: filesTab,
  },
  {
    name: "fileTransfers",
    group: "jobs",
    start: "session",
    needs: ["filesTab"],
    run: fileTransfers,
  },
  {
    name: "keptLayouts",
    group: "jobs",
    start: "session",
    needs: ["filesTab"],
    run: keptLayouts,
  },
  {
    name: "fileJob",
    group: "jobs",
    start: "session",
    needs: ["filesTab"],
    run: fileJob,
  },
  { name: "workspaces", group: "jobs", start: "session", run: workspaces },
  {
    name: "scriptJobWithoutPython",
    group: "jobs",
    start: "session",
    needs: ["jobs"],
    run: scriptJobWithoutPython,
  },
  {
    name: "pythonSetup",
    group: "jobs",
    start: "session",
    run: async (context) => {
      context.pythonInterpreter = await pythonSetup(context);
    },
  },
  {
    name: "pythonBridge",
    group: "jobs",
    start: "session",
    needs: ["scriptJobWithoutPython", "pythonSetup"],
    run: (context) =>
      pythonBridge({ ...context, ready: context.pythonInterpreter }),
  },
  {
    name: "scriptDrivesASession",
    group: "jobs",
    start: "session",
    needs: ["jobs", "pythonSetup"],
    run: (context) =>
      scriptDrivesASession({ ...context, ready: context.pythonInterpreter }),
  },
  {
    name: "enrichment",
    group: "jobs",
    start: "session",
    needs: ["jobs", "pythonSetup"],
    run: (context) =>
      enrichment({ ...context, ready: context.pythonInterpreter }),
  },
  { name: "sidePanels", group: "jobs", start: "session", run: sidePanels },
  {
    name: "quittingWithLiveSessions",
    group: "jobs",
    start: "session",
    needs: ["jobs"],
    run: async (context) => {
      context.cutByClosing = await quittingWithLiveSessions(context);
    },
  },
  {
    name: "restart",
    group: "jobs",
    start: "session",
    needs: [
      "terminalComforts",
      "pasteSafety",
      "workspaces",
      "pythonSetup",
      "sidePanels",
      "quittingWithLiveSessions",
    ],
    run: async (context) => {
      const { app, devtools } = await restart(context);
      Object.assign(context, pageTools(app, devtools));
    },
  },
  {
    name: "keptSessionWindows",
    group: "jobs",
    start: "workspace",
    run: async (context) => {
      const { app, devtools } = await keptSessionWindows(context);
      Object.assign(context, pageTools(app, devtools));
    },
  },
  {
    name: "vault",
    group: "jobs",
    start: "workspace",
    needs: ["credentialProfiles"],
    run: async (context) => {
      (await vault(context)).close();
    },
  },
];
