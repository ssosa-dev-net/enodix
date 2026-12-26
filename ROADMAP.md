# Roadmap

What comes next for enodix, what is not yet verified, and what is not
planned. What each release added is in [CHANGELOG.md](CHANGELOG.md).

## Principles

- **Daily use drives the order.** Features are built in the order they are
  needed in real network work, since that is what can be verified.
- **Local and trusted.** The app holds some of the most sensitive passwords
  an organisation has, so it stays on your computer: no telemetry, no
  accounts, no cloud. The only connection it makes on its own is the update
  check, which can be turned off; [docs/trust.md](docs/trust.md) lists every
  connection and what is kept where.
- **Solid before wide.** Hardening what exists comes before most new
  features.
- **Python is optional.** Everything except script jobs and Fill in from
  devices works without it.
- **Windows and Linux.** Both are supported; the core has no Windows-only
  assumptions.

## Next

- **An update checked end to end with the real key:** the Sandbox check
  covers the update path with a test key
  ([#88](https://github.com/ssosa-dev-net/enodix/issues/88)); a signed
  release updating itself is still checked by hand at each release.
- **An independent security review**
  ([#77](https://github.com/ssosa-dev-net/enodix/issues/77)). The project has
  reviewed itself, last in December 2026; nobody outside it has reviewed the
  code yet. [What a reviewer needs](docs/dev/security-review.md) is written down.
- **Signed Linux packages, and apt and dnf repositories**
  ([#174](https://github.com/ssosa-dev-net/enodix/issues/174)): built and tried
  with a throwaway key; they start with the first release after the project's
  own key exists ([how](docs/dev/linux-repositories.md)).

## Not verified yet

These need hardware, devices or setups the project does not have.

- **Linux beyond the checks so far.** Linux is supported; the checks run in
  CI, under WSL (XFCE and GNOME sessions, and Fedora in a container) and in a
  cloud container; see [docs/dev/linux.md](docs/dev/linux.md). Not checked: a
  Linux desktop that is not WSL, a USB serial adapter, a native GPU driver,
  KDE, SELinux on a real Fedora.
- **Real devices.** Everything is checked against virtual devices in a
  containerlab lab ([docs/dev/containerlab.md](docs/dev/containerlab.md)): SR Linux,
  cEOS, FRR, IOS-XE (CSR 1000v) and cJunos Evolved. Not checked: Cisco NX-OS
  (its platform definition is a handful of values you can correct in the
  app), the flash names of physical Catalyst switches, transfer speeds on real
  hardware.
- **Secret managers** ([#177](https://github.com/ssosa-dev-net/enodix/issues/177)).
  Reading a profile's secret from 1Password, Bitwarden, HashiCorp Vault and
  `pass` is tested with a stand-in program. How each real client is run, and
  what its errors mean, comes from its documentation.
- **The vault locking with the computer** ([#96](https://github.com/ssosa-dev-net/enodix/issues/96)).
  The tests give the app the lock and sleep events themselves; a real
  Windows lock screen, suspend or hibernation, and logind's signals on a
  real Linux desktop, are not checked by a test.

## Later, undated

- Dragging tabs out of a window and between windows
  ([#209](https://github.com/ssosa-dev-net/enodix/issues/209)); a tab's menu
  moves it already.
- Checking TLS certificates for ports a script reaches through a tunnel.
- Quick tools: ping, traceroute, a subnet calculator, MAC vendor lookup.
- A drawn topology map from the [neighbour list](docs/guide/neighbours.md).
- **Waiting until the app is further along:**
  - A macOS release
    ([#171](https://github.com/ssosa-dev-net/enodix/issues/171)).
  - Code signing for Windows
    ([#169](https://github.com/ssosa-dev-net/enodix/issues/169)). The
    installer is not code-signed (Authenticode), so SmartScreen warns the
    first time and some managed Windows computers refuse it. Updates are
    signed for the app's own updater already.
  - A phone or tablet app
    ([#173](https://github.com/ssosa-dev-net/enodix/issues/173)). The issue
    is closed and the idea is parked, not waiting on open work: it is out of
    scope for now, to be opened again once the desktop app has had its full
    release.

## Not planned

- Scanning subnets for devices. What your own devices hear over LLDP and CDP is
  in the [neighbour list](docs/guide/neighbours.md).
- A manual diagram editor.
- Telemetry, crash reporting to third parties, AI features.
- Hosted sync, accounts or any cloud service.
- Embedded web consoles or stored web logins.
- An embedded Python interpreter: the app does not run Python inside itself.
  Your own Python runs the scripts, and one that runs as a job can drive a
  session you have open, once you let it
  ([#161](https://github.com/ssosa-dev-net/enodix/issues/161)).
- Encrypting session logs, job results or config backups: left to the
  disk's own encryption
  ([#154](https://github.com/ssosa-dev-net/enodix/issues/154)).
- A NETCONF and RESTCONF client: scripts reach those ports through tunnels
  with the Python libraries engineers already use.
- Remote desktops (RDP, VNC) and a built-in X server: they are for servers,
  not for network devices.
- X11 forwarding, for 1.0
  ([#126](https://github.com/ssosa-dev-net/enodix/issues/126)): network
  devices rarely need it, and it opens a way from the device to this
  computer's screen and keyboard. If it ever comes, it is off by default and
  asks on this computer first.
- A FIPS mode: the cryptography comes from `ring` and the RustCrypto
  packages, and we know of no validated module among them.
- Importing from Termius
  ([#141](https://github.com/ssosa-dev-net/enodix/issues/141)): its
  app documents no way to export hosts, and its command line tool, which has
  one, is no longer maintained.

What this means for somebody who moves from SecureCRT, MobaXterm, PuTTY or
Termius is in
[Coming from another client](docs/guide/coming-from-another-client.md).

## Known limits

- A host key that changed is noticed when a job connects, not at pre-flight.
- Through a script's tunnel the app checks no TLS certificate; the script
  must (eAPI, RESTCONF, NX-API).
- ncclient cannot negotiate with a device for which the app trusts only an
  RSA key that it offers as `rsa-sha2-*` only (an ncclient limit).
- The Nornir plugin checks a directly reached host's key only when the app
  already trusts one for it; it gives the others no login (unless named in
  `allow_unchecked_host_keys`) and warns, naming them.
- A main window that hangs is not noticed (session windows are).
