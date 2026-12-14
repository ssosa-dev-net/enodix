Fixed

- Imports write each new host file whole before it appears, and renaming a
  host that names itself in its file puts the new name in before the file
  moves. Before, live reload, another window or `enodix-cli` could read an
  imported host as an empty file, or a renamed host under its new file name
  with its old name [412].
