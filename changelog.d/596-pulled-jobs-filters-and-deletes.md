Fixed

- A saved job, a saved filter or a folder's description, settings and tags are
  no longer saved over what a `git pull` brought before the window showed it.
  Renaming a job keeps what changed in it, a folder's settings and tags are
  saved one by one, and a filter or description changed by both of you is
  yours to choose [596].
- A host, folder, snippet, saved job, filter, platform or highlight rule that
  changed on disk since the window showed it is no longer deleted: the app says
  so and leaves it. The question about a folder comes again if its files changed since
  [596].
