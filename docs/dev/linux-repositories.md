# Signed Linux packages, and the apt and dnf repositories

How the Linux packages get a signature, and how people get enodix and its
updates from `apt` and `dnf` ([#174](https://github.com/ssosa-dev-net/enodix/issues/174)).

**Today neither is on.** All the code is there and was tried with a throwaway
key. One file turns it on: the public half of the signing key, at
`src-tauri/linux-packages-key.asc`. While the repository does not have that
file, a release is made exactly as before: the packages are not signed and there
are no repositories. The steps below are the maintainer's, once.

## What you get

- **A key pair.** The *private* half makes signatures. Only you and GitHub's
  secrets have it. The *public* half checks them, and everybody may have it.
- **Signed packages.** The Release workflow signs each `.rpm` (the signature is
  inside the file), and puts a small signature file beside each `.deb` and
  `.AppImage` (`<file>.asc`).
- **Two repositories**, on one web site that GitHub hosts for free (GitHub
  Pages): `https://ssosa-dev-net.github.io/enodix/`. People add it once. After
  that a new version arrives with the system's other updates. The Distribute
  workflow fills it, only from a release you have promoted.

This key is not the updater key of Windows ([Making a
release](releasing.md#once-before-the-first-release-the-updater-signing-key)).
Neither can stand in for the other.

## Turn it on

Steps 1 to 4 take about half an hour, and step 5 as long as a release build. Do the steps in this order: from step 4 on, a
release needs the key of step 2.

### 1. Make the key

In WSL, in an Ubuntu window. Think of a long password first and put it in your
password manager; the second command asks for it twice.

```sh
export GNUPGHOME="$HOME/enodix-linux-key" GPG_TTY=$(tty); mkdir -m 700 "$GNUPGHOME"; cd "$GNUPGHOME"
gpg --quick-generate-key "enodix Linux packages" rsa4096 sign never
gpg --armor --export "enodix Linux packages" > linux-packages-key.asc
gpg --armor --export-secret-keys "enodix Linux packages" > linux-packages-private.asc
```

You now have two files that matter. `linux-packages-key.asc` is the public
half. `linux-packages-private.asc` is the private half: **never put it in the
repository, a chat or an email**. The key has no end date, because on such a date
updates would stop for everybody.

To get at the files from Windows, run `explorer.exe .` there: it opens the folder
in a normal window. Keep that WSL window open until the end of step 4.

Keep the private file and its password in two places that are not this
computer: the password manager (as an attachment) and an encrypted USB stick
kept elsewhere. Open the copy once to see that it is all there.

### 2. Give the key to GitHub

On GitHub, in the repository: **Settings**, **Environments**, **release**. Under
**Environment secrets**, choose **Add environment secret** twice:

| Name                         | Value                                                      |
| ---------------------------- | ---------------------------------------------------------- |
| `LINUX_SIGNING_KEY`          | The whole text of `linux-packages-private.asc`, with its first and last line |
| `LINUX_SIGNING_KEY_PASSWORD` | The password of step 1                                     |

To get the text onto the clipboard, run this in the same WSL window, then paste
it into GitHub:

```sh
clip.exe < linux-packages-private.asc
```

If you use Windows' clipboard history (Windows key + V), delete the entry there
afterwards.

GitHub never shows a secret again, so this is not a backup.

### 3. Turn on GitHub Pages

**Settings**, **Pages**. Under **Build and deployment**, set **Source** to
**GitHub Actions**. That is all: nothing is published yet.

Leave **Custom domain** empty unless you mean to keep that name for good: the
address is written into the files people add to their computers.

### 4. Put the public half in the repository

This is the switch. Copy `linux-packages-key.asc` (the public one) to
`src-tauri/linux-packages-key.asc` in a pull request, or give the file to
whoever does the pull requests: it is not a secret. The checks refuse a file
with a private key in it, but by then it would already be public, so look
first: the file must begin with `-----BEGIN PGP PUBLIC KEY BLOCK-----`.

Write below, under [Where the key is](#where-the-key-is), its fingerprint
(`gpg --show-keys linux-packages-key.asc` shows it, 40 letters and digits) and where the copies are.

When the pull request is merged and you have checked the copies, delete the
folder you worked in:

```sh
gpgconf --kill all; cd; rm -r "$HOME/enodix-linux-key"; unset GNUPGHOME
```

### 5. Try it without publishing

**Actions**, **Release**, **Run workflow**, on `main`. A run by hand never
publishes. Its job **Sign the Linux packages** must end green and say `signed
the packages in ...`. If the key in the secrets is not the other half of the
one in the repository, or the password is wrong, it says so and stops.

### 6. The first release with it

Make the release as always ([Making a release](releasing.md)). After you have
promoted it and run **Distribute**, the job **Publish the Linux repositories**
shows the site's address. Then try it as a user would, in Ubuntu (WSL will do):
the commands are in the text below. `apt` must offer the new version and
install it.

### 7. Tell people

Only now, because it would not work before. Put this into
`docs/guide/linux.md`, under "Install", with the fingerprint filled in, and a
line in the changelog:

> **From the repository**, so that updates come with the system's.
>
> Debian and Ubuntu:
>
> ```sh
> sudo wget -O /etc/apt/sources.list.d/enodix.sources https://ssosa-dev-net.github.io/enodix/enodix.sources
> sudo apt update
> sudo apt install enodix
> ```
>
> Fedora and RHEL:
>
> ```sh
> sudo curl -fLo /etc/yum.repos.d/enodix.repo https://ssosa-dev-net.github.io/enodix/enodix.repo
> sudo dnf install enodix
> ```
>
> openSUSE:
>
> ```sh
> sudo zypper addrepo https://ssosa-dev-net.github.io/enodix/enodix.repo
> sudo zypper install enodix
> ```
>
> `dnf` and `zypper` show the key's fingerprint the first time and ask. It must
> be `<fingerprint>`.
>
> **To check a downloaded file**, get the key from
> `src-tauri/linux-packages-key.asc` in the repository, then:
>
> ```sh
> gpg --import linux-packages-key.asc
> gpg --verify enodix_<version>_amd64.deb.asc enodix_<version>_amd64.deb
> sudo rpm --import linux-packages-key.asc
> rpm --checksig enodix-<version>-1.x86_64.rpm
> ```

## Where the key is

Not made yet. When it is, write here its fingerprint, the date, and where the
two copies are (never the password).

## At each release

Nothing more than before. The Release workflow signs, and Distribute fills the
repositories. Some things to know:

- **One version is offered**, the newest. An older one is still on its release
  page.
- **Distribute run again for an older version** leaves the repositories alone
  and says so. It takes only the release GitHub marks as "latest".
- **A release made before the key** has unsigned packages, so it cannot go into
  the repositories; Distribute says so and leaves them out. The first one made
  with the key can.
- **A release built on your own computer** has unsigned Linux packages. Run
  Distribute for it with **Put the Linux packages in the apt and dnf
  repositories** unticked.
- **With a required reviewer on the `release` environment**, GitHub asks for your
  approval more than once in a release: before the Windows builds, before the
  Linux packages are signed, and in Distribute.

## If something goes wrong

- **A release must go out and signing fails.** Fix the secret (step 2) and choose
  **Re-run failed jobs** on the run: nothing is published until every job is
  green. To go without a signature, take `src-tauri/linux-packages-key.asc` out
  of the repository in a pull request, wait until CI is green on `main`, delete
  the tag (`git push origin :v<version>` and `git tag -d v<version>`), and tag
  the new commit. The repositories then stay at the version before.
- **The key or its password is lost.** Installed copies go on working. Updates
  from the repositories stop until each user adds the repository again, since
  their computers trust only the old key. Make a new key (steps 1, 2 and 4), and
  say so in the release notes and in the guide.
- **The private key got out.** Do the same, at once. Whoever has it can sign a
  package that those computers accept, if they can also change the web site or
  stand between it and the user. Change both secrets in GitHub too.
- **To stop offering a bad version**, promote a fixed release and run Distribute
  for it. In a hurry, **Settings**, **Pages**, **Unpublish site** takes the
  repositories off; `apt` and `dnf` then report an error, and nothing that is
  installed changes.

## How it works

`scripts/linux-packages.mjs` does all of it, and says at its top how it is
called.

- **Release** (`release.yml`): the job `sign-linux` runs between the builds and
  `collect`. The builds never see the key, since they run other people's code
  (build scripts, npm tools). The job checks every signature it made against
  the public half in the repository. `SHA256SUMS.txt` and the attestations are
  made afterwards, of the signed files.
- **Distribute** (`distribute.yml`): the job `linux` downloads the release's
  packages, checks them against `SHA256SUMS.txt` and their signatures, writes
  the lists `apt` and `dnf` read, and signs those lists. The job
  `linux-publish` puts the site on GitHub Pages; it has no key.
- **What a user's computer checks.** `apt` checks the signed list, which has each
  package's SHA-256; `enodix.sources` carries the public key and binds it to
  this repository alone. `dnf` and `zypper` check the signed list and the
  signature inside the package.
- **Limits.** GitHub allows a site of 1 GB and about 100 GB of downloads a
  month; one version of the four packages is about 115 MB. The lists have no
  end date, so somebody who controls a user's network could keep an old list in
  front of them, and hide that there is an update.
- **Tests.** `npm run test:linux-packages` (Linux; CI runs it) makes throwaway
  keys and small packages, and has the real `apt` and `dnf` read the
  repositories, and refuse changed ones. Not tried: zypper, a `dnf` install of
  the real .rpm on Fedora, and GitHub Pages itself, which step 6 shows.
