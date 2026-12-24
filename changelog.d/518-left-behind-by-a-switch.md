Security

- After a switch to another workspace, nothing left open from the one before
  acts on a host or a credential profile of the same name in the new one.
  Before, **Connect all** and the closed tabs of a restored layout opened the
  new workspace's hosts, a login form still open sent the user name and
  password typed for one device to another, the form for a profile in
  **Credentials** saved over the new workspace's profile, and **Files** in a
  session window opened the files of the other device. These now close with
  their workspace and a notice says what closed, **Files** says which
  workspace to open first, and the app refuses whatever names a host, a
  profile or a secret of a workspace that is not the open one [518].
