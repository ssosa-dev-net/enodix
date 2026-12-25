Fixed

- Opening a saved layout asks first if a platform or highlight rule form is not
  saved. What you typed was dropped without a word [678].
- A saved layout opened while an import runs waits for the import. A host that
  the import marks as production came back as an ordinary one, and connected at
  once if you had chosen that for restored tabs [678].
- On Linux, files that arrive in a new folder of the workspace while the computer
  is busy are no longer missed until the next change [678].

For contributors

- Two tests that failed now and then on a busy computer wait for what they test:
  the calls of the secret managers' stand-ins, and a tunnel's port that another
  test was given [678].
