Security

- A vault file put back older than the one last saved on this computer (a
  backup, a sync that rolled it back) is still opened, and the app now says
  so after the unlock, with a way to take it as the current one. A vault
  file deleted while the vault is on no longer makes the app use the
  keychain in its place without a word: it says the file is missing and
  offers to look again or to turn the vault off, and `enodix-cli` refuses
  with the reason. Both rest on a small record in the local data folder
  that holds no secret [98].
