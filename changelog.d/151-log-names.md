New

- **Choose where session logs go and what the files are called.** Preferences
  has a **Log folder** (a full path; empty keeps the app's own folder) and a
  **File name** template with the host name, address, protocol, device user,
  date and time parts and a ticket, such as `{ticket}_{host}_{date}` for
  `CHG12345_r1_2026-11-28.log`. A ticket in the name is asked over the pane as
  the session opens. Whatever goes into a name is made safe, so no host name or
  ticket can write outside the folder. A workspace can suggest a log folder
  with `log_folder` in its `_workspace.yaml`, but logs go there only after you
  say yes in Preferences [151].
- Tabs that run the system's `ssh` (the way out for devices that need
  outdated algorithms) are logged like other sessions [151].

Changed

- Logs of a workspace are kept in a folder named after the workspace folder
  and a short form of its id, so two workspaces whose folders share a name no
  longer write into one tree. The first time a workspace opens, its earlier
  logs move there; if another workspace you use has a folder of the same name,
  they stay where they are for you to move [151].
