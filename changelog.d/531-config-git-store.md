Changed

- **Config git store** in **Preferences** now counts for the open workspace
  only, and a repository takes one workspace. Before, two workspaces with a
  host of the same name overwrote each other's file in the one repository.
  **If you use the git store with several workspaces, choose a repository for
  each after the update.** Until then the first to be backed up keeps the one
  you named and the others are not committed, even where no names clash. Their
  backups are kept, and a run in the app gives the reason; a scheduled one
  gives it only in its output, with exit status 1 [531].

Fixed

- A hook or a signing prompt that hangs once no longer stops the config git
  store for good. Git's lock file stayed behind, and every later backup, and
  your own `git add`, failed until you deleted it. If a repository is stuck
  already, delete the lock file that git names one last time [531].
