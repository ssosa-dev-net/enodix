# The spare update key

Every installed copy accepts an update only if it is signed with the release
key. If that key is lost, no installed copy can update itself again, and
everybody has to install the next version by hand. A spare key prevents that:
the app is built with the public halves of **both** keys, and accepts a
release signed with either. Releases are signed with the release key as
always; the spare key stays put away until the day it is needed (#175).

It helps only copies that were built with it, so make it before a release, not
after the release key is gone.

A key is two files: the **private** half signs, and must stay secret; the
**public** half (its name ends in `.pub`) only checks, and is built into the
app for everybody to see.

- [Make the spare key](#make-the-spare-key), once, about fifteen minutes
- [If the release key is lost or leaks](#if-the-release-key-is-lost-or-leaks)
- [What it does not cover](#what-it-does-not-cover)
- [How it works](#how-it-works)

## Make the spare key

You need a Windows computer with the repository, and two USB sticks that you
can put in two different places. The steps call the first one `F:`; use the
letter Windows gives yours.

1. Make up a new, long password (not the release key's). Save it in the
   password manager, and write it on paper as well: if the password manager
   is what you lose one day, the release key goes with it, and the spare key
   must still open. Keep the paper away from the sticks.

2. Put in the first stick. Open PowerShell and go to the repository:

   ```powershell
   cd E:\Projects\enodix
   git switch main
   git pull
   npm ci
   ```

3. Make the key, straight onto the stick, so that it is never on the
   computer's own disk:

   ```powershell
   npx tauri signer generate -w "F:\enodix-spare.key"
   ```

   It asks for the password twice and shows nothing while you type. The stick
   now holds two files: `enodix-spare.key` (private) and
   `enodix-spare.key.pub` (public).

4. Copy the public file, **the one that ends in `.pub`**, into the
   repository:

   ```powershell
   copy "F:\enodix-spare.key.pub" src-tauri\updater-spare-key.pub
   ```

5. Check that the key opens and that it is the one the app will trust:

   ```powershell
   npm run update-key:check -- "F:\enodix-spare.key"
   ```

   Type the password. It must end with `OK. This is the spare key`. Compare
   the 16 characters after it with what step 6 shows later.

6. Put the second stick in as well (the steps call it `G:`), copy the key
   from stick to stick, never by way of the computer's own folders, and check
   the copy:

   ```powershell
   copy "F:\enodix-spare.key" "G:\"
   npm run update-key:check -- "G:\enodix-spare.key"
   ```

   With one USB port only, use a hub.

7. Take both sticks out and put them in two different places, neither beside
   this computer. Don't put the private file in the password manager, in cloud
   storage, in an email or in a chat, and don't add it to GitHub's secrets.

   An encrypted vault (a folder that a program encrypts and opens with a
   password) can take the place of the sticks: make the key inside the opened
   vault, and use its drive letter in the steps above. The vault itself may lie
   in cloud storage, since what is in it is encrypted there. Then keep a copy of
   the whole vault somewhere else too, and be sure that you can open it without
   this computer and without the password manager.

8. Put `src-tauri/updater-spare-key.pub` into `main` with a pull request. It is
   public, so it may be seen by anybody. The checks refuse it if it is not a
   public key, or if it is the release key again. Write in
   [Making a release](releasing.md), beside where the release key is kept,
   where the two sticks (or the vault) are: in general words, since anybody can read it, and
   never the password.

From then on `npm run release` prints `the app also trusts the spare updater
key` and its 16 characters. Without the file it says that there is no spare key,
and builds as before.

**Check the release key the same way** while you are at it, on each of its
backups: `npm run update-key:check -- <file>` must say `This is the release
key`. If a backup had to be downloaded for the check (from the password
manager, say), delete that file afterwards and empty the Recycle Bin. Once a year, check all of them again: a stick can die without telling.

## If the release key is lost or leaks

The spare key becomes the release key, and a new spare key takes its place.

1. Put in two new sticks (`F:` and `H:` here) and make a **new** spare key with a
   new password (steps 1 to 3 above), but don't put the sticks away yet:

   ```powershell
   npx tauri signer generate -w "F:\enodix-new-spare.key"
   copy "F:\enodix-new-spare.key" "H:\"
   ```

2. In the repository, on a branch: the spare's public half takes the release
   key's place, then the new spare's public half takes the spare's.

   ```powershell
   copy src-tauri\updater-spare-key.pub src-tauri\updater-key.pub
   copy "F:\enodix-new-spare.key.pub" src-tauri\updater-spare-key.pub
   ```

3. Put in a stick with the old spare key (`G:` here) and check all three
   files, the old spare first:

   ```powershell
   npm run update-key:check -- "G:\enodix-spare.key"
   npm run update-key:check -- "F:\enodix-new-spare.key"
   npm run update-key:check -- "H:\enodix-new-spare.key"
   ```

   The first must now say `This is the release key`, the other two `This is the
   spare key`. In [Making a release](releasing.md), write down the new release
   key's 16 characters and where both keys are now kept, instead of the lost
   one's.

4. Replace the two secrets that sign releases with the old spare's file and
   password (see [Making a release](releasing.md); the second line asks for the
   password):

   ```powershell
   Get-Content -Raw "G:\enodix-spare.key" | gh secret set TAURI_SIGNING_PRIVATE_KEY --env release --repo <owner>/enodix
   gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD --env release --repo <owner>/enodix
   ```

5. Merge the branch, and make a release the usual way. The release script
   refuses to finish if the secrets and the public key don't belong together.
   Every installed copy that knows the spare key updates itself to it. Then put
   all sticks away again, in different places.

6. Before promoting it, let an installed copy of the previous version install
   the pre-release ([Checking the update path](releasing.md#checking-the-update-path),
   owner step 1).

If the key **leaked**, do this at once and say so in the release notes: a copy
goes on trusting the leaked key until it has installed the new release.

If the **spare** key is lost or leaks, make a new one and replace
`src-tauri/updater-spare-key.pub` before the next release. Copies already
installed keep trusting the old spare key until they update, so a leaked spare
key is as urgent as a leaked release key.

## What it does not cover

- **Copies built before the spare key was added**, up to and including 0.9.0.
  They know the release key only, and refuse a release signed with the spare
  key. If the release key is lost they need one installation by hand.
- **Copies that skip a change of keys.** A copy knows the two keys of its own
  version. After the change above it accepts what the old spare key signs, so
  it can skip versions; after a second change it can't, unless it installed a
  release in between. So change keys only when you must.
- **A leaked key.** The spare key lets you ship the release that drops the
  leaked key. It does not stop that key from working before then.

## How it works

- `scripts/release.mjs` writes the public halves into the build's updater
  configuration: `pubkey`, and `sparePubkey` if
  `src-tauri/updater-spare-key.pub` exists (or `ENODIX_UPDATER_SPARE_PUBKEY` is
  set). The Tauri updater knows one key and does not read the second.
- `latest.json` has one signature for each installer, and a signature names
  the key that made it. `SpareKey` in `enodix_core::update` compares that name
  with the spare key's, and only then does the shell (`find_update`) give the
  updater the spare key instead of the release key. The name proves nothing:
  the updater still checks the signature itself, and that it was made for the
  version announced, exactly as with the release key.
- Tests, all with throwaway keys: `src-tauri/src/tests/updater.rs` (the real
  updater accepts a release signed with the spare key in a copy that knows
  both, and refuses it in one that knows only the first),
  `scripts/updater-keys.test.mjs`, and step (c) of the update path in Windows
  Sandbox.
