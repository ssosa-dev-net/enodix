# Legacy crypto

Old network equipment often speaks only SSH algorithms that are no longer
considered safe. The **Legacy crypto** setting (`legacy_crypto: true` in a
host file or a folder's `_folder.yaml`, or "Legacy crypto" in the side
panel) lets a session reach such equipment. It is off by default and is
inherited like the other settings. A jump host uses its own setting, not
the setting of the host it leads to. A quick connection has a box of its own
for it.

Your organisation can forbid outdated algorithms for everybody on a
computer ([A policy for everybody on a computer](policy.md)). The switch is
then locked, a workspace that turns it on changes nothing, and the tab with
the system's ssh client is closed too. A device that needs outdated
algorithms is refused, and its message says why.

![A session's message when it cannot agree on algorithms with a device](../images/legacy-crypto.png)

## What the switch changes

With the switch **off**, a session offers only modern algorithms:

| Kind         | Offered, in order of preference                                                                                                                                                                                                                                                      |
| ------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Key exchange | `mlkem768x25519-sha256`, `curve25519-sha256`, `curve25519-sha256@libssh.org`, `ecdh-sha2-nistp256`, `ecdh-sha2-nistp384`, `ecdh-sha2-nistp521`, `diffie-hellman-group-exchange-sha256`, `diffie-hellman-group18-sha512` … `group15-sha512`, `diffie-hellman-group14-sha256` |
| Host key     | `ssh-ed25519`, `ecdsa-sha2-nistp256`/`384`/`521`, `rsa-sha2-512`, `rsa-sha2-256`                                                                                                                                                                                                     |
| Cipher       | `chacha20-poly1305@openssh.com`, `aes256-gcm@openssh.com`, `aes128-gcm@openssh.com`, `aes256-ctr`, `aes192-ctr`, `aes128-ctr`                                                                                                                                                        |
| MAC          | `hmac-sha2-512-etm@openssh.com`, `hmac-sha2-256-etm@openssh.com`, `hmac-sha2-512`, `hmac-sha2-256`                                                                                                                                                                                   |

With the switch **on**, a session also offers these, after the modern ones
(a device that speaks both still gets a modern algorithm):

| Kind         | Added                                                                                                 |
| ------------ | ----------------------------------------------------------------------------------------------------- |
| Key exchange | `diffie-hellman-group14-sha1`, `diffie-hellman-group-exchange-sha1`, `diffie-hellman-group1-sha1`     |
| Host key     | `ssh-rsa` (RSA with SHA-1), `ssh-dss` (DSA)                                                           |
| Cipher       | `aes256-cbc`, `aes192-cbc`, `aes128-cbc`, `3des-cbc`                                                  |
| MAC          | `hmac-sha1-etm@openssh.com`, `hmac-sha1`                                                              |

`ssh-rsa` host keys count as legacy, as in OpenSSH since 8.8: a device that
can only sign with SHA-1 needs the switch.

A session that uses any of these algorithms shows a **Legacy crypto**
marker in its header; hovering over it lists the algorithms, per jump host
and for the device.

### RSA login keys

An RSA _login_ key signs with SHA-2 when the device says that it accepts it,
and with SHA-1 when it does not. For now it does so whether the switch is on
or off, and also where your organisation forbids outdated algorithms.

**This will change.** A coming release will refuse a login that an RSA key
can only sign with SHA-1, unless Legacy crypto is on for that host or jump
host. Where your organisation forbids outdated algorithms, it will always be
refused. Until then every such login still works, and enodix tells you which
ones they are:

- A session says so in its terminal while it connects, naming the device or
  the jump host, and in its log. A telnet or raw TCP session does so for its
  jump hosts. The **Files** and **Port forwards** tabs say it too.
- The **Legacy crypto** marker shows also with the switch off, and lists
  `ssh-rsa (login key's signature)`.
- A **job** names the hosts above its results once it has ended, and so does
  its kept run, also one that a schedule started; `enodix-cli run` and
  `enodix-cli backup` print it below their summary. The hosts count as done as
  before.
- The **tunnels of a script** name the jump host where the script's warnings
  go. Whether the script's own login to a device uses SHA-1, enodix cannot
  tell.

A job or a tunnel names a jump host only once it has got past it: if the next
jump host or the device cannot be reached, or refuses an SSH login, only that
reason is given.

Nothing is said when the switch is on, except in the marker's list. The back
up on login says nothing of its own, because its session does.

To be ready, use an Ed25519 or ECDSA login key, or turn on SHA-2 signatures
(`rsa-sha2-256`, `rsa-sha2-512`) on the device by updating it. If neither is
possible, turn on Legacy crypto for the host.

## Python scripts

The Python libraries (Netmiko, scrapli, NAPALM) make their own SSH connection,
and the versions enodix installs no longer have the SHA-1 key exchanges and
`ssh-rsa` host keys. So for a host with Legacy crypto on, enodix logs in to the
device itself, as it does for a job, and carries the session between the script
and the device. A script that uses the enodix inventory for Nornir needs no
change, and **Fill in from devices** does the same for the devices it asks
(Cisco IOS, IOS XR and NX-OS, and Arista EOS). Another script asks for it
([Devices that need outdated algorithms](../../python/README.md#devices-that-need-outdated-algorithms)).

It needs what a job needs: a saved login, and a host key you trusted once in
enodix. Without them the host is left as it was, and the script's output says
why. A device that asks a question at login, such as a one-time code, refuses the
script's login. What enodix checks, and who can use the connection, is in
[Security and trust](../trust.md#tunnels-that-log-in-to-the-device).

The connection from enodix to the device uses the outdated algorithms, with all
that means: someone on the way may be able to read or change it. The script's
output names the algorithms that were used. A snippet job reaches such a device
too, and so does a script that types into a session you have open.

## When negotiation fails

When a device has no algorithm in common with the session, the session
closes and shows what the device offered (key exchange, host key, cipher
and MAC) and the SSH version it names. **Copy** on that card copies these for
a report. enodix adds neither the name nor the address of the host, but look
at the version: a device can be set up to say more there. The card also says
whether turning on Legacy crypto would help. When the device offers only
unsupported algorithms, it says that the switch
would not help.

### Group exchange sizes

With the Diffie-Hellman group exchange
(`diffie-hellman-group-exchange-sha256`, and `-sha1` with the switch on),
the device picks a group of a size the session asks for:

| Legacy crypto | Smallest group taken | Asked for | Largest |
| ------------- | -------------------- | --------- | ------- |
| Off           | 3072 bits            | 8192 bits | 8192    |
| On            | 2048 bits            | 3072 bits | 8192    |

A smaller group is never taken. When the device sends one, enodix connects
once more without the group exchange, if the device also offers a fixed
group the session takes: `diffie-hellman-group14-sha256` or stronger, or,
with the switch on, `diffie-hellman-group14-sha1`. The new connection offers
nothing the first did not, and leaves out `diffie-hellman-group1-sha1`,
whose group has 1024 bits. The first connection ends before the host key is
checked and before the login, so it uses up no login attempt.

A device's group arrives before anything proves who sent it. Somebody who can
change the traffic can therefore send a small group themselves and so bring
about the second connection, with a fixed group where the device would have
sent a larger one. They gain no more than that: the second connection uses
only what your settings allow, and its host key is checked as always. This
concerns only devices that offer none of the ECDH, Curve25519 or ML-KEM
exchanges in the first table, which a session prefers.

Otherwise the session closes, and its message names the size the device
sent, such as "The device sent a 2048-bit key-exchange group". It says that
turning on Legacy crypto would help when the session would then take the
group (2048 bits) or `diffie-hellman-group14-sha1` instead. When neither is
so, the message offers the system's ssh client, as for unsupported
algorithms below.

## Limits

Support is best effort. It covers what the SSH library (`russh`) provides;
the project does not fork or patch it. These outdated algorithms stay
unsupported even with the switch on, so a device that offers nothing else
of a kind cannot be reached:

- MACs: `hmac-md5`, `hmac-md5-96` and their `-etm` forms (every MD5-based
  MAC), `hmac-sha1-96` (truncated SHA-1), `hmac-ripemd160`, and UMAC
  (`umac-64`, `umac-128`).
- Ciphers: `arcfour`, `arcfour128`, `arcfour256` (RC4), `blowfish-cbc`,
  `cast128-cbc`, `rijndael-cbc@lysator.liu.se`.
- Key exchange: GSS-API (`gss-*`) and RSA key exchange (`rsa1024-sha1`).
  A group exchange that sends a group smaller than 2048 bits, unless the
  device also offers a fixed group of 2048 bits or more
  ([Group exchange sizes](#group-exchange-sizes)).
- Host keys: X.509 certificates (`x509v3-sign-rsa`, `x509v3-sign-dss`).
  A device that offers one host-key algorithm and signs with another (SHA-1
  where it offered `rsa-sha2-256` or `rsa-sha2-512`, say) is refused with
  the switch on or off, as OpenSSH refuses it: the session says the host
  key's signature was not valid for the key exchange, or not of the
  algorithm agreed. That is also what a downgrade by someone in the middle
  looks like, so it is never let through; the device's SSH server needs
  updating. A signature that does not verify at all is refused with the
  same words.
- SSH protocol 1.

These are not planned. MD5, RC4, Blowfish and SSH-1 are broken, not merely
old, and supporting them would mean carrying a patched copy of the SSH
library. A device that offers nothing else of a kind has to be reached
another way.

## Reaching a device the switch cannot

In order of preference:

1. **Update the device**, or turn on a stronger algorithm in its SSH
   settings. Most firmware that can run a newer image also offers
   `aes128-ctr` and `hmac-sha1`.
2. **Telnet or serial**, which need no algorithms. Telnet sends everything,
   including the password, in the clear; use it only on a management
   network you trust, or the console port.
3. **The system's own SSH client** (`ssh`) in a local shell. When a
   session of a workspace host fails because the device offers only
   unsupported algorithms, its message has an **Open with the system ssh
   (insecure)** button. It opens a tab running the computer's own `ssh`
   with the outdated algorithms allowed, and the header shows an
   **Insecure** marker. This is not an enodix SSH session: enodix does
   not use the credential profile's password (you type it in the
   terminal; only the profile's username and key file are passed). It is
   as insecure as the algorithms the device forces on it. The button is
   in a session window's tabs too: there it opens the tab in the main
   window, and the failed tab in the session window closes. The tab is logged like any
   session when the host's logging is on (see
   [Session logs](sessions.md#session-logs)): the log's header says
   `Protocol: system ssh` and names the client as insecure, and the password
   you type at the client's prompt is not in it (the client does not echo
   it).

   **The host key is checked against enodix's own list**, the one its SSH
   sessions use, not against your `~/.ssh/known_hosts`:

   - When enodix already trusts a key for the host, the client is given
     that key (and any certificate authority of yours that vouches for
     the host) and nothing else, with strict checking. A device that
     presents another key is refused: the client says the host
     identification has changed and the connection is not made. Its
     advice to edit the file it names does not apply: that file is a
     temporary copy. If the device's key really changed, remove the old
     key from `<data folder>\known_hosts` and open the tab again.
   - When enodix has no key for the host, it first has the client fetch
     the device's key (no login is tried), then shows you the key's type
     and fingerprint as for any new host. **Trust and remember** or
     **Trust once** lets the client connect with that key alone;
     with **Cancel** the client never connects. A host enodix trusts only
     through a certificate authority, that presents a plain key rather
     than a certificate, is asked about the same way, with a warning that
     the device did not present a certificate your authority signed;
     Cancel has the focus. If the key cannot be fetched
     (the device cannot be reached, or the client cannot agree on
     algorithms with it) nothing is asked: the client runs with no key for
     the host, so it stops and its own message says why. A device that
     does not answer within 15 seconds ends the tab with a message saying
     the key could not be fetched in time.
   - A key a `@revoked` line names for the host is refused without
     asking, with a message that says it is revoked.

   **Your `~/.ssh/config` no longer applies to this tab.** The client
   reads no configuration file (`ssh -F none`), so `Ciphers`,
   `KexAlgorithms`, `MACs`, `HostKeyAlgorithms`, a per-host
   `IdentityFile`, `User`, `HostName`, `Port`, `ProxyJump`,
   `ProxyCommand`, a `KnownHostsCommand` or a shared connection written
   there are all ignored. What the client is given instead:

   - the outdated algorithms it knows (the table below), added to its own
     defaults;
   - the host's address and port, and the credential profile's username;
   - the profile's key file when the profile logs in with one (`-i`, with
     `IdentitiesOnly`, so only that key is offered; you type its
     passphrase in the terminal). A relative path is taken from enodix's
     own working folder, as for an SSH session. A path with `${` in it
     ends the tab before the client starts, with a message: the client
     would read it as a variable. Move or rename that key file. With no key file, the client offers its
     default keys (`~/.ssh/id_*`) and your SSH agent's, as it would
     anyway;
   - enodix's host keys, as above;
   - no escape character: a line that begins with `~` goes to the device
     as it is, and is no command to the client (close the tab to end the
     session).

   A DSA (`ssh-dss`) key of yours was usable only when your config turned
   on `PubkeyAcceptedAlgorithms +ssh-dss` for the host; that no longer
   applies, so such a key is not offered. Use a password, an RSA key, or
   a session started by hand.

   **A host behind jump hosts is reached through them.** The computer's
   `ssh` does not connect to the jump hosts: enodix does, with its own SSH,
   exactly as for an SSH session through them. Each jump host's key is
   checked against enodix's list (a new one is asked about in the tab, a
   revoked one is refused), and each logs in with its own credential
   profile, or asks for its login in the tab. enodix then opens a tunnel:
   a new port on `127.0.0.1` that takes one connection, which the last
   jump host carries to the device; the port stays held, accepting nothing
   else, until that connection ends. The client connects to that port and
   checks the device's key (by the device's name, not by `127.0.0.1`), as
   above. Only the leg from the last jump host to the device uses the
   outdated algorithms. A jump host that cannot reach the device ends the
   tab with a message that names it, before the client starts, and the
   tab's header names the jump host as for an SSH session. The log's
   header lists the jump hosts.

   The tunnel's port is reachable from your computer only, but by any
   program on it, of your account or another, for the moment between
   opening and the client's connection: a program that connected first
   would get the one connection to the device instead (it skips the jump
   hosts' logins, not the device's), and the tab's client would then be
   refused and say so. enodix does not yet check that the connection comes
   from your own account, which matters on a computer others log in to. The port and the jump hosts' connections close when
   the tab's session ends. When the jump host itself is the one that
   offers only unsupported algorithms, the button is not offered: enodix
   connects the jump hosts itself, and would fail the same way.

   The keys are written for each session into a new folder in your
   temporary folder that only your account can open, and removed when
   the session ends. A folder left behind by a crash is removed the next
   time a system ssh tab opens, once it is older than ten minutes and no
   session is using it.

   **What this reaches depends on the client.** A current OpenSSH has
   itself dropped some of these algorithms, and refuses a whole option
   that names one it does not know. enodix therefore asks the client
   (`ssh -Q`) what it knows and passes only that; if the client cannot be
   asked, it passes none and the client's own message shows. The tab opens
   first and its status line says "Connecting: asking ssh which algorithms
   it supports…" while it asks (a client can be slow the first time);
   closing the tab then starts nothing. As the two
   clients on the computer this was written on report it (OpenSSH for
   Windows 9.5 and OpenSSH 10.6 from Git):

   | Offered by the device | Reached | Not reached |
   | --- | --- | --- |
   | Ciphers | `aes128-cbc`, `aes192-cbc`, `aes256-cbc`, `3des-cbc` | `blowfish-cbc`, `cast128-cbc`, `arcfour`, `arcfour128`, `arcfour256`, `rijndael-cbc@lysator.liu.se` |
   | MACs | `hmac-sha1`, `hmac-sha1-96`, `hmac-md5`, `hmac-md5-96` | `hmac-ripemd160` |
   | Key exchange | `diffie-hellman-group1-sha1`, `diffie-hellman-group14-sha1`, `diffie-hellman-group-exchange-sha1` | |
   | Host key | `ssh-rsa`; `ssh-dss` with 9.5 | `ssh-dss` with 10.6 |

   So a switch whose oldest offer is CBC with SHA-1 or MD5 and a 1024-bit
   fixed group (`diffie-hellman-group1-sha1`) is still reached. OpenSSH
   too refuses a group exchange group smaller than 2048 bits: it reaches
   such a device only when the key exchange it picks is a fixed group. A device that offers only Blowfish, CAST or RC4
   ciphers, only a RIPEMD MAC, only a DSA host key (with a 10.6 client) or
   SSH-1 is not: use an older OpenSSH client (a build from before these were
   removed, run by hand), telnet or the console port. "Known to the client"
   is what `ssh -Q` lists; a device can still refuse the connection for
   another reason. This list was checked by having the client read the
   arguments, not by connecting to an old device. Only `hmac-md5` is also
   tried by logging in: every night the tab opens on a current OpenSSH server
   that is limited to it.

If you need a device that none of these reach, please
[report it](https://github.com/ssosa-dev-net/enodix/issues/new?template=bug_report.yml)
with what **Copy** on the card of the failed connection gives.
