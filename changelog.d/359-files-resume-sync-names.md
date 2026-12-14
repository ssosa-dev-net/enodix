Fixed

- Files: a resumed transfer goes on only while the file it copies has the
  size and time it had when its part was started; otherwise it says why and
  sends the whole file again. A resumed download is compared whole with the
  device's checksum where its platform has a checksum command [359].
- Files: Synchronise checks each copy's target again just before it starts
  and before the copy is put in place, and leaves out (and lists) one
  changed since the comparison, holding a mirror's deletions back; partial files
  of unfinished transfers are never copied or deleted; Both ways warns above
  the list, and needs its own yes, when the device's file times are before
  2000 or most files' times are hours apart [359].
- Files: a name the device lists with a blank at its start or end is used
  as it is, never trimmed into another file's name; the stall rule counts
  per request, so a request the device never answers stalls while another
  transfer runs, and one answered late, out of order, does not; the fetch job refuses the same Windows device names as the
  Files tab (`COM0`, `LPT0` and the superscript digits too); the editor's
  scratch folders live in the app's data folder and old ones are removed at
  start [359].
