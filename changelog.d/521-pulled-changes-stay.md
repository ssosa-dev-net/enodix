Fixed

- Saving a host no longer undoes what a `git pull` brought while you edited it.
  Custom fields, tags, web links, port forwards and pinned buttons are compared
  one by one, so a colleague's change to one stays beside yours to another. If
  both of you changed the same one, or the same field, the editor shows both
  values and saves nothing until you choose **Keep mine** or **Take theirs**
  [521].
- A snippet, a platform or a highlight rule that changed on disk since you
  opened it is no longer saved over without a word. The editor shows both
  versions as soon as the file changes, and asks which to keep [521].
