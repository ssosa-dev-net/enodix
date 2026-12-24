Fixed

- Over SCP, a file that was deleted on the device while it was open in the
  file editor can be saved again: Save asks, as it does over SFTP, where it
  used to show only an error. A device that refuses to give the file back in
  other words is asked about too, with those words [594].
- Over SFTP, saving a file that was opened through a link replaces the file
  the link leads to. The link used to become a plain file, and the file it
  led to kept its old text [594].
