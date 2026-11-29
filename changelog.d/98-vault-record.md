Security

- A vault file put back older than the one this computer last saw (a
  backup, a sync that rolled it back) is still opened, and the app now says
  so after the unlock, with a way to take it as the current one. This
  covers vault files written from this version on: one written by 0.8.1 or
  before, which includes every backup made before upgrading, is not
  noticed. A vault file deleted while the vault is on no longer makes the
  app use the keychain in its place without a word: it says the file is
  missing and offers to look again or to turn the vault off, and
  `enodix-cli` refuses with the reason. Both rest on a small record in the
  local data folder that holds no secret [98].

Changed

- The notices at the bottom of the window (a job still running, a window
  not answering, the update, credential request and vault cards, and the
  card of the last layout) are stacked in one column at the bottom right,
  so none covers another's buttons at any window width [98].
