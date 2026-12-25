# Coming from another client

enodix can bring your hosts over from SecureCRT, MobaXterm, PuTTY and KiTTY
([Import hosts](inventory.md#import-hosts)). Some things those programs and
Termius do, it does not. This page lists the main ones, so that you find out
before you move and not on the day you need one.

You do not have to remove the old program. For most rows below the simplest
answer is to keep it for that one thing.

There is no import from Termius. Its app documents no way to export hosts, and
its command line tool, which has one, is no longer maintained. An SSH config or a CSV file you make from them can be imported.

## What enodix does not have

| Feature                                 | Found in                       | In enodix                                              | What to do instead                                                  |
| --------------------------------------- | ------------------------------ | ------------------------------------------------------ | ------------------------------------------------------------------- |
| Kerberos logins (GSSAPI)                | SecureCRT, PuTTY               | No. Waits until somebody asks                          | [Run `ssh` yourself](#run-ssh-yourself), or keep the old program    |
| Smart cards (PIV, CAC, PKCS #11)        | SecureCRT                      | No. Waits until somebody asks                          | [Run `ssh` yourself](#run-ssh-yourself), or keep the old program    |
| A FIPS mode                             | SecureCRT on Windows           | No. Not planned                                        | Keep a program with a validated library where the rules ask for one |
| SSH protocol 1                          | SecureCRT, PuTTY               | No. Not planned                                        | Telnet or the console port, or keep the old program                 |
| The RC4 and Blowfish ciphers            | PuTTY                          | No. Not planned                                        | Telnet or the console port, or keep the old program                 |
| X11 forwarding                          | SecureCRT, MobaXterm, PuTTY    | No. Not planned for 1.0                                | [Run `ssh` yourself](#run-ssh-yourself) with an X server of your own |
| A built-in X server                     | MobaXterm                      | No. Not planned                                        | A separate X server, or keep the old program                        |
| Remote desktops (RDP, VNC)              | MobaXterm, SecureCRT (RDP, on Windows) | No. Not planned                                | Your system's own remote desktop program                            |
| A macOS version                         | SecureCRT, Termius             | [Later](https://github.com/ssosa-dev-net/enodix/issues/171), no date | Keep the old program on the Mac                       |
| A phone or tablet app                   | Termius, SecureCRT (iOS)       | Out of scope for now                                   | Keep the old program there                                          |
| Shared vaults and single sign-on        | Termius                        | No, and no accounts or cloud service                   | [A team's own secret manager](#logins-a-team-shares)                |

What the other programs have was read on their makers' own pages in December
2026 ([SecureCRT](https://www.vandyke.com/products/securecrt/features.html),
[MobaXterm](https://mobaxterm.mobatek.net/features.html),
[PuTTY](https://the.earth.li/~sgtatham/putty/0.85/htmldoc/Chapter4.html),
[Termius](https://termius.com/enterprise)). The programs were not run side by
side, and one that is not named in a row may have the feature too.

If you need one of the rows that wait until somebody asks,
[open an issue](https://github.com/ssosa-dev-net/enodix/issues/new/choose)
and say what you connect to with it.

## Why not

- **RDP, VNC and an X server** are for servers. enodix is for network
  devices, which are managed from a terminal. The imports from MobaXterm and
  SecureCRT list such sessions as not supported and leave them out.
- **X11 forwarding** would also give the device a way to the screen and
  keyboard of your computer.
- **FIPS.** enodix's cryptography comes from the `ring` library and the
  RustCrypto packages. We know of no validated module among them, so enodix
  makes no FIPS claim. Turning off outdated algorithms, which
  [a policy](policy.md) can do for everybody on a computer, is not a FIPS
  mode.
- **SSH protocol 1, RC4 and Blowfish** are broken, not merely old.
  [Legacy crypto](legacy-crypto.md#limits) lists every algorithm that stays
  out, and which older ones the switch does turn on.

## Run ssh yourself

A [local shell](sessions.md#local-shell) is a terminal tab on your own
computer. The `ssh` command you run in it is your system's, with your own
`~/.ssh/config`, so it can do what that client can: with OpenSSH,
`-o GSSAPIAuthentication=yes` for Kerberos, `-I` for a smart card's PKCS #11
library, `-X` for X11. Whether each works depends on how your client was
built and on the device.

A smart card may also work in a session of enodix: a profile set to **SSH
agent** uses whatever keys your agent holds, and OpenSSH's agent can load a
card's (`ssh-add -s`). This has not been tested.

A connection made with that `ssh` is not a session of enodix: the host's credential profile, jump
hosts and trusted host keys are not used, it is not logged, and jobs and
multi-send skip it.

## Logins a team shares

A workspace in git shares hosts, snippets and jobs, never logins. Each person
sets up the credential profiles the workspace names. A profile can read its
secret from the team's own secret manager (1Password, Bitwarden, HashiCorp
Vault or `pass`), which then decides who may see it. See
[Secrets kept in a secret manager](credentials.md#secrets-kept-in-a-secret-manager).
