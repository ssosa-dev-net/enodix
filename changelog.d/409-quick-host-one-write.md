Fixed

- Saving a quick session as a host writes its file once, whole. Before, the
  file was written with the address alone and then again with the rest, so
  live reload, another window or `enodix-cli` could read a host without its
  jump host, port or other settings in between, and a crash there left it
  that way on disk [409].
