New

- **Export hosts…**, in the Hosts view's add menu, saves the hosts the tree
  shows (the typed words and the saved filter) as CSV in the columns the CSV
  import reads, so importing the file brings them back with their folders,
  tags, custom fields and own settings, or as JSON, the inventory that
  `enodix-cli inventory` prints, when the file name ends in `.json`. A CSV
  holds what each host sets itself, not what it inherits; folder settings and
  settings the import has no column for are not in it, and no secret is ever
  written. What was left out is said when the file is saved [148].
