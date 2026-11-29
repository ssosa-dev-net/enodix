Security

- A build installs updates only if its updater requires the signature to
  name the version it was signed for, as release builds always have: the
  release server cannot pass an older signed installer off as a newer
  one. A build configured otherwise, or allowing a downgrade or turning
  off a check of the download, only announces updates [98].
