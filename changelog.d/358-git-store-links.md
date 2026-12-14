Security

- The config git store no longer writes through a link: a symbolic link,
  junction or hard link planted in the repository (as a host's file or one
  of its folders) is not followed, that host's file is not written and the
  run says why, while the other hosts are still committed. The folder named
  must now be the top of its own git repository: a subfolder of another
  repository's work tree, or a relative path, is refused [358].
