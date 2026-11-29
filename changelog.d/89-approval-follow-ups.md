Security

- More characters that show as nothing are refused in a platform
  definition's commands and file folder, and written out where a definition
  is shown for approval: blank-looking letters and marks (such as the
  Hangul fillers and the braille blank) and the variation selectors. The
  credential profile named in the backup on login question is written out
  the same way [89].

Fixed

- Approvals kept by an earlier build are read again: a backup on login
  approved before its address, port and profile were part of the approval
  asks once more, and the approved definitions stay approved. When your
  answer to the backup on login question cannot be kept on this computer,
  a bar says so and the backup runs this once [89].
- A file job's pre-flight no longer says that a definition waiting for
  approval sends its commands and types the enable secret: it says the
  file is sent into the definition's file folder, and names it [89].

Security

- A platform definition whose file folder is a path SCP cannot take is
  now refused when the workspace is loaded, naming the character, instead
  of loading quietly and failing a file job later. The rule is SCP's even
  on a device that offers SFTP, since the same definition is used for
  both, so a folder with a letter outside ASCII is refused too [91].
