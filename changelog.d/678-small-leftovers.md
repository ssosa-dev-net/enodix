Fixed

- Opening a saved layout asks first if a platform or highlight rule form is not
  saved. What you typed was dropped without a word [678].
- A saved layout opened while an import runs waits for the import. A host that
  the import marks as production came back as an ordinary one, and connected at
  once if you had chosen that for restored tabs [678].
- On Linux, files that arrive in a new folder of the workspace while the computer
  is busy are no longer missed until the next change [678].

For contributors

- Three tests no longer fail now and then on a busy computer: one read a line
  before all of it was written, one waited on a port that another test had been
  given, and one asked for a second transfer after the first was over [678].
