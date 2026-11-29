Fixed

- The move to the new identifier now finishes when a WebView2 cache was
  left under the old local name after the commit: that cache is deleted,
  and a note that cannot take a folder's place says what is in the way.
  A marker naming the old folder in other letters (Windows) is taken up
  as that folder's, and one this version cannot read names every folder
  where the data may be. Where the file system cannot rename without
  replacing, a file is moved through a hard link, which never replaces
  anything [185].
