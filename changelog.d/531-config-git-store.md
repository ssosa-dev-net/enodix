Changed

- **Config git store** in **Preferences** now counts for the open workspace
  only, and a repository takes one workspace. Before, two workspaces with a
  host of the same name overwrote each other's file in the one repository. If
  you use the git store with several workspaces, the first to be backed up
  keeps the repository you named; the others say that they need one of their
  own [531].

Fixed

- A hook or a signing prompt that hangs once no longer stops the config git
  store for good. Git's lock file stayed behind, and every later backup, and
  your own `git add`, failed until you deleted it [531].
