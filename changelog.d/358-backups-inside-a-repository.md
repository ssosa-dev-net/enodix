Changed

- **Config git store** can be a folder inside another git repository, which
  was refused before. Preferences says what follows (every backup commits into
  that repository, and the configurations go wherever it is pushed) and asks
  once before the first commit. A schedule or `enodix-cli` refuses such a
  folder until you allowed it in the app. Nothing is committed while that
  repository is in the middle of a merge or a rebase, or on no branch [358].
- A **Config git store** that is a submodule asks once too, also one you use
  already, and needs a branch checked out in it. Until then nothing is
  committed there and each run says why [358].
