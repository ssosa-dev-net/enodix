# Containerlab device suite

A slower, opt-in test suite that opens real sessions to network operating
systems on a containerlab server, through the core's public
API, the same way the app does (a workspace host, a credential profile,
`Profiles::profile_target`, host-key checks, session logs, jobs and config
backups with the built-in platform definitions). The topology has Nokia SR
Linux, Arista cEOS, FRR, Cisco IOS-XE (CSR 1000v) and Juniper cJunos
Evolved; any other device can be added to the lab file. Nine more nodes,
old OpenSSH and Dropbear servers each limited to one outdated SSH set, are
for the legacy crypto switch ([Legacy SSH nodes](#legacy-ssh-nodes), passed
on 2026-12-20).

Every check passes against the topology's Nokia SR Linux 24.10.1, Arista
cEOS 4.36.0.1F, FRR 10.2.1, Cisco CSR 1000v (IOS-XE 17.03.08) and Juniper
cJunos Evolved 25.4R1.13-EVO (containerlab 0.83.0, through the containerlab
server as the jump host), first run 2026-11-14 (the platform checks and the
Cisco and Juniper nodes since #47, the files check since #108, first run
2026-11-21). The README's tested-platforms list comes from these runs.
Since #134 cEOS and the CSR 1000v have login banners (and the CSR a
message of the day) all the time; the whole suite passed with them on
2026-11-21. Both send `banner login` as the SSH authentication banner;
cEOS also prints it before `Username: ` on telnet.

## What it checks, per device

| Check                          | What passes                                                                                                                                      |
| ------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------ |
| ssh login and command          | Log in with the device's profile, get the prompt, run `command`, its output matches `expect`, `exit` ends the session from the device's side      |
| host keys                      | The first connection asks about the device's host key (and the jump host's); the next connection, same store, asks nothing                       |
| wrong password                 | A wrong password ends in "authentication failed". Each run makes one failed login per device: mind lockout policies                              |
| terminal size                  | `size_command` prints the size the session opened with, and the new size after a resize (only where `size_command` is set)                       |
| large output with flow control | `large_command` prints at least `large_min_bytes`; while the reader stalls for 3 s, no more than the flow-control window (256 KiB + a batch) arrives |
| session log                    | The session's log file holds the command output as plain text (no control sequences)                                                             |
| login banner                   | Only where the entry has `login_banner` (or `motd`): a session opened as the app's terminal opens it (`login_banner: true`) shows every line of the banner, in order, before the first prompt; one opened as jobs, backups and file connections open theirs (`login_banner: false`) shows none of its lines. The `motd` is shown by both, after the banner. The config backup check then also checks that the backup does not start with either text and holds none of their lines more often than the text itself does (a configuration may hold them once, in its `banner` commands) |
| telnet                         | Log in by telnet (answers typed into the terminal), run `command`. Then a second session with a 2 s connect timeout is left quiet for 8 s, through four of the timing marks a quiet telnet session asks the device for (#133): the device shows nothing for them, and `command` still works afterwards (cEOS 4.36.0.1F: passed on 2026-11-21); only where `telnet` is set, and behind a jump host only with `telnet_address` (the check does not tunnel telnet) |
| telnet login answered          | A telnet login answered from the credential profile (#131), in a workspace of its own with `answer_login: true`, nothing typed: the prompt comes, the username then the password were answered once each (so a `Password:` in the banner was not), the password is not echoed on screen. In the session log, counted from the line where the username was answered (cEOS's banner line ending in `#` looks like a prompt), there is exactly one password question before the prompt, it ends its line, and the next line holds nothing typed. Where the password differs from the username, it must also appear nowhere on screen or in the log. With `ENODIX_LAB_DUMP=<folder>`, a failure writes the log there with the password replaced by `<PW>`. Same conditions as telnet. cEOS 4.36.0.1F (ceos1, its banner holding "The word Password: in this banner is not a question."): passed on 2026-12-02. ceos1's password equals its username (the image's admin/admin), so the "appears nowhere" check could not be made on it |
| telnet enable answered         | Enable mode entered over telnet after a login answered from the credential profile (#131), in a workspace of its own with the entry's `platform`, `answer_login: true` and `enter_enable: true`, nothing typed: the login, then the enable secret answered once (`LoginAnswered.enable`), and the last line is the device's prompt ending in `#`. The enable secret must appear nowhere on screen or in the session log; a failure's message has the secret and the password replaced. Needs `telnet` (and `telnet_address` behind a jump host), a password, a platform and `enable_secret` on the same entry (as `ceos1-enable` with `telnet: 2323` and `telnet_address` added, and the check named in its `checks`). cEOS 4.36.0.1F (ceos1-enable over telnet through the lab server, its banner holding "Password:"): passed on 2026-12-03, logged in and entered privileged mode with nothing typed, the enable secret answered once and nowhere on screen or in the log |
| config backup job over telnet  | A config backup job over telnet (#134), in a workspace of its own with the entry's `platform` and `answer_login: true` (no `enter_enable`: the job enters privileged mode itself, with the entry's `enable_secret` if it has one): pre-flight marks the host telnet, the job logs in by the session's answers with nothing typed, keeps a version that ends as `config_end` says, and its output holds neither the password nor the enable secret. Same conditions as telnet, and a platform. cEOS 4.36.0.1F (ceos1 and ceos1-enable over telnet through the lab server): passed on 2026-12-03, 62 lines kept ending "end"; the password equals the username on this lab, so its absence was not checked there (the in-process tests check it) |
| paging off                     | A job driven by the device's built-in platform definition runs `paging_command` (more lines than a job's 100-row terminal): no pager (`--More--`, `---(more)---`, ...) shows and the job ends at the prompt; the job runs a copy of the definition with no pager pattern (`plain-<name>`), so a pager the job answered cannot hide a paging command that did not work |
| pager answered                 | A job driven by the built-in definition turns paging back on (`paging_on`: `terminal length 24`, `terminal paginate` on FRR vtysh, `set cli screen-length 24` on Junos; SR Linux does not page and leaves the check out) and runs `paging_command`: the job answers each pager the device shows with the definition's pager pattern, ends at the prompt with more than 24 lines and no pager line in the kept output (#157; run 2026-12-02: `lab_pager` passed on ceos1 (2470 lines), csr1 (7606 lines) and cjunos1 (1801 lines) with no pager line kept; frr1-vtysh refused `terminal length 24` (`% Please use "terminal paginate" instead`), so it is to be rerun with `terminal paginate`; srl1 has no paging command) |
| stops at the first error       | A snippet job with the device's `command`, a line every device refuses (`show enodix-no-such-thing`; a single unknown word would do on IOS what it does for a host name: connect) and `command` again, driven by the built-in definition, fails the host at line 2 of 3 with the device's own error line (matched by the definition's error patterns), and `command` is typed once: the third line is never sent (#156; run 2026-12-02 on srl1, ceos1, frr1-vtysh, csr1 and cjunos1, each stopped at `show enodix-no-such-thing` with the line after it not sent; frr1 has no built-in definition, and the -enable entries leave the check out) |
| config backup                  | A config backup job keeps the configuration without the prompt (its last line matches `config_end`); a second backup of the unchanged device keeps nothing new, so the definition's ignored lines cover what changes by itself |
| privileged mode                | Only where the definition has a privilege command: a job's `privilege_check` command shows `privilege_expect` (level 15). On an entry with an enable secret (the two privilege-1 logins): the device asked for it, and a job with a wrong secret fails the host as refused |
| fill in from devices           | Only with `ENODIX_LAB_PYTHON` (a Python with NAPALM): the app's script (`python -m enodix.enrich`, from `python/`) runs as a job for every device whose definition has a NAPALM driver that checks the host key (cEOS, IOS-XE; not Junos), through the headless binary's tunnels (`enodix-cli tunnel`, opened by the package) when there is a jump host, after a terminal session through the chain has trusted the keys; every device reports vendor, model, serial number and OS version, and applying writes them |
| tunnel ports                   | Only with `ENODIX_LAB_PYTHON`: a script (`crates/core/tests/lab/tunnel_ports.py`) opens the headless binary's tunnels with ports 830 and 443 named, through the jump host, after a terminal session has trusted the keys; ncclient reaches NETCONF on the `junos` device's port 830 with the device's key checked against the keys the app trusts, gets the running configuration, and is refused with another key in its known-hosts file; an HTTPS eAPI call (requests) runs `show version` on the `ceos` device's port 443. A check whose library that Python lacks, or whose platform the lab file has no device of, is NOT CHECKED |
| second channel and backup on login | A session opened with the host's backup on login reports it saved; then a second shell channel on that session's connection is opened: accepted (the command runs there, the terminal is untouched) or refused (then the backup used a second connection) |
| files                          | What [Files on the lab devices](#files-on-the-lab-devices) says the device offers, on a file connection of its own (as a Files tab and a file job make one), with a 300 KiB file. SFTP: the platform's file folder (else the login's) is listed, the file is uploaded with its size checked, downloaded and compared, renamed and deleted. A device without SFTP: the fall back to SCP happens by itself, the file is sent to the platform's file folder, fetched and compared (an `ios` device takes it at `flash:` and gives it back from `bootflash:`, the same storage on the CSR 1000v); it stays on the device under the fixed name `enodix-lab-check.bin` (SCP cannot delete), replaced by each run. On an `ios` device the folder is then listed from its `dir`, as the Files tab does (#689): every line of the answer must be understood and the file be there with its size (not run yet). A device that lacks the settings of step 1 (`lab/configs/csr1-files.cfg`, `lab/configs/cjunos1-files.set`) is NOT CHECKED, with the device's words and the app's hint as the reason |
| upload checksum                | An upload checked on the device (#166): the file `enodix-lab-checksum.bin` (300 KiB) is sent to the platform's file folder (else the login's) through the transfer engine with `UploadCheck::of(platform, true)`, so the platform's checksum command runs on an exec channel (beside SFTP on its connection, on the upload's hidden temporary name before it is renamed (#522), and once more on the file's own name if the command could not read that one, or on a connection of its own after the SCP fall back) and what it prints must be the file's checksum (MD5 on `ios`, SHA-256 elsewhere). A host with no platform is NOT CHECKED; a vtysh login refuses `frr`'s `sha256sum` (it has no shell), which is the designed Not verified and passes; any other device whose answer cannot be read, or that will not run the command, FAILS with its words, and the command in the platform definition is what to fix. Run on 2026-12-02: srl1 (`bash sha256sum`, SHA-256, over SFTP), ceos1 (SHA-256, SFTP), csr1 (MD5, SCP), cjunos1 (SHA-256, SFTP) verified; frr1-vtysh not verified as designed; frr1 not checked (no platform). NX-OS has no lab device, so its command is untried |

The output of every check (pass, fail or not checked, with the negotiated
algorithms) is printed, so run it with `--nocapture` (the npm script does).
A check that ran on no device fails with `NOT CHECKED on any device` and
the reasons, unless the lab file names it in
[`left_out`](#checks-left-out-on-purpose) (#491). The suite's telnet check
does not go through the jump host (the app itself can since 0.8.0), so telnet is checked on cEOS,
which the topology configures for telnet and publishes on the server's port
2323; the lab file's `telnet_address` sends the telnet check there directly. The topology's cEOS
config also turns on eAPI over HTTPS (`management api http-commands`,
`protocol https`) for the tunnel ports check; cJunos Evolved needs NETCONF on
830 turned on by hand after each deploy (step 1 below). When the output
fitted in the flow-control window, the large-output check says so, since
flow control was then not exercised.

In the suite's own terminal checks, a prompt counts once the output ends
with it and nothing more arrives for 300 ms, so output that briefly ends
in `#` or `>` is not taken for one. Jobs (the platform checks) are
stricter since #136: see [How a job finds the end of a
command](#how-a-job-finds-the-end-of-a-command). Device names may not
start with `_` or be `clab-server` (the suite's own files).

Containerlab gives its devices no serial console, so nothing here checks
serial sessions. Jobs and config backups on serial consoles (#134) are
verified only in-process: `crates/core/tests/serial_jobs.rs` drives them
against a console simulated behind a virtual serial port
(`tests/support/console.rs` over `tests/support/serial.rs`). The built-in
platforms' logout commands (`logout_command`) were not tried on a console.

## Running it

1. Deploy the lab on the containerlab server (you do this; the suite never
   deploys anything). The repository's topology is
   `lab/enodix-test.clab.yml`, with startup configs under `lab/configs/`.
   FRR needs an image with an SSH server, built from `lab/frr/`:

   ```sh
   docker build -t enodix-frr:latest lab/frr
   ENODIX_LAB_PASSWORD=<frr root password> sudo -E containerlab deploy -t lab/enodix-test.clab.yml
   ```

   cEOS (`ceos:4.36.0.1F` in the topology) must be imported into Docker
   first (`docker import`), as Arista distributes it only to registered
   users. The CSR 1000v image (`vrnetlab/cisco_csr1000v:17.03.08`) is
   built with [vrnetlab](https://github.com/srl-labs/vrnetlab) from Cisco's
   qcow2, and cJunos Evolved (`cjunosevolved:25.4R1.13-EVO`) is loaded from
   Juniper's download; both are VMs (KVM, about 4 and 8 GB of memory) and
   take several minutes to boot after the deploy. Remove a node from the
   topology (and the lab file) if its image is not available. The FRR image
   must be rebuilt after `lab/frr/` changes (#47 added the `vtysh` user).

   cJunos Evolved gets no startup configuration from the topology and
   boots with a minimal one (host name `HOSTNAME`, SSH only, no root
   password, so nothing can be committed). Once it answers on SSH, log in
   as `admin` and set what the suite expects: the host name (the
   `junos` prompt is `admin@cjunos1>`), a root password (Junos commits
   nothing without one) and NETCONF over SSH on port 830 (the tunnel
   ports check):

   ```text
   configure
   set system host-name cjunos1
   set system root-authentication plain-text-password
   set system services netconf ssh
   commit and-quit
   ```

   `plain-text-password` asks for the new root password twice; the lab
   uses the `admin` login's password for it (nothing in the suite logs in
   as root).

   For file transfers (#96), two devices need more after each deploy,
   pasted by hand like the lines above (the topology gives neither a
   startup configuration): `lab/configs/cjunos1-files.set` on cjunos1
   (the SFTP server, and a route back to your own network for reaching it
   without the jump host) and `lab/configs/csr1-files.cfg` on csr1 (the
   SCP server and SSH bulk mode, then `write memory`). The other devices
   offer SFTP and SCP as the topology deploys them. What each offers is in
   [Files on the lab devices](#files-on-the-lab-devices).

   For the enable password question (#113), csr1 also needs
   `lab/configs/csr1-privilege.cfg` pasted after each deploy (a login at
   privilege 1 and an enable secret, then `write memory`). cEOS has the
   same in its startup configuration (`lab/configs/ceos1.cfg`).

   For login banners (#134), csr1 also needs `lab/configs/csr1-banner.cfg`
   pasted after each deploy (a `banner login` and a `banner motd`, then
   `write memory`); cEOS has its `banner login` in its startup
   configuration. The texts are awkward on purpose, as real banners often
   are (several lines, a line ending in `#`, one ending in `>`, the word
   `Password:` inside a sentence), and the lab file's `login_banner` and
   `motd` must say the same lines (the example file does).

   Docker inside a Proxmox LXC container needs two entries in the
   container's `/etc/pve/lxc/<id>.conf` on the Proxmox host (besides
   `features: nesting=1` and `lxc.apparmor.profile: unconfined`), then a
   restart of the container:

   ```ini
   # Docker sees AppArmor as off, so it never runs apparmor_parser (which
   # fails without cap_mac_admin: "docker-default profile could not be
   # loaded", exit 243, for docker build and containerlab's -netns sidecar).
   lxc.mount.entry: /dev/null sys/module/apparmor/parameters/enabled none bind,optional 0 0
   # Keep sys_time and sys_rawio, which SR Linux's sr_device_mgr needs
   # (without them SR Linux never starts its management server or SSH).
   lxc.cap.drop:
   lxc.cap.drop: mac_admin mac_override sys_module
   ```

2. Write a lab file, outside git: copy `lab/lab.example.yaml` to
   `lab/lab.yaml` (ignored by git) or anywhere else, and fill in the
   server's address and username and each device's management address.

3. Set the environment and run, from the repository root:

   ```sh
   export ENODIX_LAB_CONFIG=/path/to/lab.yaml   # not needed for lab/lab.yaml
   export ENODIX_LAB_SRL_PASSWORD=...           # whatever password_env names
   export ENODIX_LAB_CEOS_PASSWORD=...
   export ENODIX_LAB_PASSWORD=...               # default for devices without password_env
   npm run test:lab
   ```

   For `lab_enrichment` and `lab_tunnel_ports`, also
   `export ENODIX_LAB_PYTHON=<python>` (without it both fail, unless
   `left_out` names them).
   That Python needs NAPALM for `lab_enrichment`, and ncclient and
   requests for `lab_tunnel_ports` (`pip install napalm` brings all three;
   else `pip install ncclient requests`). The package `enodix` comes from
   this repository's `python/` folder; nothing else is needed.

   `npm run test:lab` (`scripts/test-lab.mjs`) builds `enodix-cli`, runs
   `cargo test -p enodix-core --test containerlab -- --ignored --nocapture --test-threads=1`
   and writes the [result file](#the-result-file). To run one check, add a
   test name (`npm run test:lab -- lab_files`):
   `lab_ssh_login_and_command`, `lab_host_keys`,
   `lab_wrong_password`, `lab_terminal_size`,
   `lab_large_output_with_flow_control`, `lab_session_log`,
   `lab_login_banner`, `lab_telnet`, `lab_telnet_login_answered`,
   `lab_paging`, `lab_error_stop`, `lab_config_backup`, `lab_privilege`,
   `lab_second_channel`, `lab_files`, `lab_enrichment`, `lab_tunnel_ports`,
   `lab_legacy_ssh`, `lab_login_questions` and the others in
   `crates/core/tests/containerlab.rs`.

Without a lab file `npm run test:lab` fails: nothing was checked. So does a
lab file that cannot be used (a missing password variable, an unknown key,
`ENODIX_LAB_CONFIG` naming a missing file). `npm run check` and `cargo test`
never run the lab tests (they are `#[ignore]`d); they do run the suite's own tests, which
check the lab file parsing and run every check against the in-process
servers.

### Checks left out on purpose

A lab that cannot make a check says so in its lab file, with the reason:

```yaml
left_out:
  tunnel ports: no Python with ncclient and requests on this computer
  legacy ssh: the legacy nodes are not deployed
```

The names are those of the table above, and `legacy ssh` and `login
questions` for the nodes below. A check named here is not run, and the
result file shows the reason. Any other check needs at least one device
that passed it and none that failed.

### The result file

Each run writes `lab/results/lab-<date>-<commit>.md` (not in git): the commit
and whether the working tree had changes, the date, each device of the lab
file with its version, and each check as passed, failed, not checked, left
out or not run, with its devices. A run of some of the checks, or of a tree
with changes, says in the file that it is no evidence for a release. A run
that stops before its end (Ctrl+C) writes none.

The file is made to be attached to a release's public ticket: it holds the
devices' names in the lab file but no address or password of the lab, and
of a failure only its device; the reason is in the terminal's output.

The version is read from what `command` prints when the "ssh login and
command" check runs, with the platform's pattern; `version` in the lab file
(a regular expression with one group) replaces it, and `not read` means it
matched nothing. The patterns were written from the usual output of each
platform and have not yet been tried on the lab, so compare the first result
file with the devices. The legacy and login nodes are listed by name only:
their versions are those of the images the topology names.

A lab that cannot run all its nodes at once is checked in several runs on
the same commit, each with a lab file of the nodes that are up; every run
has its own result file.

The table of tested platforms in the README takes its date and versions
from the result files of the newest release that has them. Update it in a
pull request after the run: a change of documents alone needs no new run.

## Legacy SSH nodes

Nine container nodes for the [legacy crypto](../guide/legacy-crypto.md)
switch (#82), in the topology next to the devices: an old OpenSSH and
Dropbear, each limited to exactly one legacy set, so that a refusal is about
that set and nothing else (what the set does not name stays modern). They
are built from source tarballs checked against their published SHA-256
(`lab/legacy/`), log in as `enodix` with the password of
`ENODIX_LAB_PASSWORD` (what the topology gives each container, as it does
for `frr1`), and have no platform: the device checks do not run on them.

Built, deployed beside the main lab (as a lab of their own on its
management network) and run on 2026-12-20: `lab_legacy_ssh` passed on all
nine nodes, through the jump host. The first build and run found two
faults, fixed since: Dropbear 2022.83 did not build with ECDSA or Ed25519
left out while its security-key host keys were on (`DROPBEAR_SK_KEYS 0`
now), and sshd 7.5 offers `rsa-sha2-512` and `rsa-sha2-256` beside
`ssh-rsa` for any RSA key whatever `HostKeyAlgorithms` says, so ossh-group1
signed with SHA-2 (the image now drops that line of `sshd.c`, and the node
offers `ssh-rsa` alone, as servers before 7.2 do). What the app shows on
these nodes (the checklist at the end of this section) was not looked at;
its MD5 items are checked every night against another server, see there.

| Node             | Software          | Limited to                                                                              | Address       |
| ---------------- | ----------------- | --------------------------------------------------------------------------------------- | ------------- |
| ossh-group1      | OpenSSH 7.5p1     | `diffie-hellman-group1-sha1`, `3des-cbc`, `hmac-sha1`, an `ssh-rsa` host key            | 172.20.30.21  |
| ossh-gex1024     | OpenSSH 7.5p1     | `diffie-hellman-group-exchange-sha1`, a moduli file of 1024-bit primes only             | 172.20.30.22  |
| ossh-gex2048     | OpenSSH 7.5p1     | `diffie-hellman-group-exchange-sha1`, a moduli file of 2048-bit primes only             | 172.20.30.23  |
| ossh-dss         | OpenSSH 7.5p1     | an `ssh-dss` host key                                                                   | 172.20.30.24  |
| ossh-aes128cbc   | OpenSSH 7.5p1     | `aes128-cbc`                                                                            | 172.20.30.25  |
| ossh-md5         | OpenSSH 7.5p1     | `hmac-md5` (the session has no MD5 MAC)                                                 | 172.20.30.26  |
| dbear-group1     | Dropbear 2022.83  | the same as ossh-group1                                                                 | 172.20.30.27  |
| dbear-dss        | Dropbear 2022.83  | the same as ossh-dss                                                                    | 172.20.30.28  |
| dbear-aes128cbc  | Dropbear 2022.83  | the same as ossh-aes128cbc                                                              | 172.20.30.29  |

Both images take the set from `ENODIX_LEGACY_SET` (`group1`, `gex1024`,
`gex2048`, `dss`, `aes128-cbc`, `md5`). OpenSSH 7.5p1 is linked against
OpenSSL 1.0.2u (both built in the image) and its `sshd_config` is written at
start by `lab/legacy/openssh/start.sh` (`KexAlgorithms`, `HostKeyAlgorithms`,
`Ciphers`, `MACs`, one host key); the moduli are generated while the image is
built (safe primes from `openssl dhparam`, so the 2048-bit build takes a few
minutes). Dropbear chooses its algorithms when it is built, so its image holds
one build per set, each with its own `localoptions.h-*`, and the start script
runs the one for the node's set. Dropbear has no group exchange and no MD5
MAC; there is no old IOS node, as no such image is available.

Build the images and deploy (on the containerlab server; the suite never
does this):

```sh
docker build -t enodix-legacy-openssh:7.5p1 lab/legacy/openssh
docker build -t enodix-legacy-dropbear:2022.83 lab/legacy/dropbear
ENODIX_LAB_PASSWORD=<password> sudo -E containerlab deploy -t lab/enodix-test.clab.yml
```

To deploy only these nodes, a copy of the topology with the other nodes
removed does it; nodes you do not deploy are removed from the lab file too.
The lab file lists them under `legacy_nodes` (`lab/lab.example.yaml`); a
lab file without that list names `legacy ssh` in `left_out`, or the check
fails.

`npm run test:lab` (or `cargo test -p enodix-core --test containerlab
lab_legacy_ssh -- --ignored --nocapture`) runs the check, `lab_legacy_ssh`,
per node, through the jump host with the core's public API:

| Node's set                      | Legacy crypto off                                                                                                                  | Legacy crypto on                                                                                                                                                       |
| ------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| group1, gex2048, dss, aes128-cbc | Refused with a negotiation failure for the set's kind (key exchange, host key or cipher) that lists what the node offered and says "turning on legacy crypto for this host would help" (`legacy_crypto_would_help`) | Connects; the session's negotiated algorithms (the header's "Legacy crypto" mark) list the set's algorithms in `legacy`                                              |
| gex1024 | The same (key exchange) | Expected to connect: OpenSSH 7.0 and later never sends a group under 2048 bits (and the session asks for 2048 at least), so with only 1024-bit moduli the sshd falls back to a built-in group. The lab node checks that fallback. The session's refusal of a 1024-bit group ("even with legacy crypto on", `refused_group_size` 1024) is accepted if it happens, but no lab node is expected to produce it: it is covered only in-process (`tests/group_exchange.rs`) |
| md5                             | Refused for the MAC; the failure says "legacy crypto would not help" (`unsupported_even_with_legacy_crypto` is the MAC)            | Refused again, "even with legacy crypto on"; the core's system ssh host (`Profiles::system_ssh_host`: the node's address, port and login, with the containerlab server as its one jump host) and target (`system_ssh_target`, program `ssh`, `-p`, `-l`, `--`, the address) are what the app offers instead |

The system ssh tab goes through jump hosts: the app connects the jump host
with its own SSH library and hands the client a loopback port tunnelled to
the node. The suite checks only what the app would run (the host with its
one jump, and the client's command line from `SystemSshTarget::command`);
it opens no tunnel and starts no client. Logging in to the MD5-only node
with the system ssh tab is the interface's. `npm run test:linux-desktop`
does it every night ([linux.md](linux.md)), against the computer's own
OpenSSH limited to `hmac-md5`: without a jump host, and with a key in the
agent instead of a password. These nodes themselves were not looked at in the
app on 2026-12-20, and stay a checklist:

1. In the app, add `ossh-md5` (172.20.30.26, user `enodix`) behind the
   containerlab server as its jump host, as the lab file's hosts are (or
   directly, from a machine that routes to the lab network), and open it:
   the failure card says the device offers only `hmac-md5` and legacy
   crypto would not help, and offers the system ssh client.
2. Open it in a system ssh tab: the client logs in (it asks for the password
   itself), as long as the machine's `ssh` still knows `hmac-md5`.
3. For every other node: the card of the refusal offers to turn on legacy
   crypto; after turning it on the session opens and the header shows the
   "Legacy crypto" mark.

## Logins that ask a question

Added by #85. Built, deployed beside the main lab (as a lab of their own on
its management network) and run on 2026-12-20: `lab_login_questions`
passed on all four entries of the example lab file (pam1, pam1-expired,
ceos-tacacs on cEOS 4.36.0.1F, frr1-behind-pam1), each wrong code one
attempt and the right one accepted straight after. The first run found
that `expired` was refused before its change request: with `nullok`, the
code module answers PAM_IGNORE for an account with no secret file, which
the stack sent to `authfail`; `lab/logins/pam/pam-sshd` now passes it on
(`ignore=ignore`). Jobs, file jobs and tunnels never answer a login question
(they leave the host out and say which question), so these nodes check the
terminal and the reason a job gives.

| Node (`lab/enodix-test.clab.yml`) | What it is | Built from |
| --------------------------------- | ---------- | ---------- |
| `pam1` (172.20.30.31) | OpenSSH on Debian 12, keyboard-interactive only, through PAM: account `otp` is asked its password and then `Verification code: ` (Google Authenticator's PAM module, fixed test secret `ENODIXLABTESTSEC`); account `expired` has the right password, expired with `chage -d 0` | `lab/logins/pam/`, Debian packages (`openssh-server`, `libpam-google-authenticator`), image `enodix-pam:latest` |
| `tacacs1` (172.20.30.40) | tac_plus-ng with the PAM backend (`pammavis`), account `enodixtac`: password and the same one-time code | `lab/logins/tacacs/`, tac_plus-ng at commit `352a170f` of github.com/MarcJHuber/event-driven-servers, built from a source archive checked against its SHA-256, image `enodix-tacacs:latest` |
| `ceos-tacacs` (172.20.30.41) | a second cEOS (the image `ceos1` uses) whose logins go to `tacacs1` (`lab/configs/ceos-tacacs.cfg`), local `admin` as the fallback | the owner's imported cEOS |

What the owner must supply: Docker on the lab server for the two images, and
the cEOS image already imported for `ceos1` (nothing else: no new licences,
no vendor download). `ENODIX_LAB_PASSWORD` is every account's password, as
for FRR. The one-time code is the TOTP of the lab's fixed test secret,
`ENODIXLABTESTSEC`: the topology passes `pam1` and `tacacs1` only
`ENODIX_LAB_PASSWORD`, so their start scripts (`lab/logins/*/start.sh`)
use their default secret, and the suite assumes the same unless a
`login_nodes` entry gives `otp_secret` (or a fixed `code`). That is how
the nodes were deployed and run on 2026-12-20. To use another secret, add
`ENODIX_LAB_OTP_SECRET` to the `env:` of both nodes in a copy of the
topology and give the same value as `otp_secret` in the lab file. This
computer's clock and the nodes' must agree to about 30 seconds.

TACACS+ asks one question. tac_plus-ng cannot ask a separate code: its
multi-factor support is a push to a phone. So the node asks `Password+OTP: `
and takes the password with the six digits behind it (`forward_pass`); the
app answers a question for the login's own password from the stored one and
asks the user for any other, so this prompt (which is not the plain
`Password:`) reaches the user. A RADIUS server with an Access-Challenge
would ask two separate questions; there is none in the lab.

The suite's check (`lab_login_questions`, `crates/core/tests/lab/logins.rs`)
reads `login_nodes:` from the lab file (`lab/lab.example.yaml`; without
nodes there, name `login questions` in `left_out`). Kinds `pam-otp`,
`pam-expired`, `tacacs-otp` and `jump-otp` (a device behind the `pam-otp`
node, which asks its code as a jump host; the example reaches FRR through
`pam1`). For a code node:

1. a terminal login shows the node's question (on `pam1` the code question;
   the password was answered from the profile) and the right code logs in;
2. a wrong code ends in "authentication failed" after one question, and
   the right code works right after. Both PAM stacks lock an account at two
   failed logins for 120 seconds (`pam_faillock`, `deny=2`), so the second
   login works only if the app made exactly one attempt: this is the lockout
   check. If it fails, unlock with `docker exec pam1 faillock --user otp
   --reset` (`enodixtac` on `tacacs1`);
3. a job on the host is left out and the reason names the question ("the
   login asked "Verification code:" ...; a job never answers login
   questions"); the jump host's question names the jump host as the one
   that asks.

For `pam-expired`: a terminal login shows the change request and the app
answers nothing of it. OpenSSH's sshd with PAM runs the password change on
the session's terminal, so the request normally shows in the terminal
("You are required to change your password immediately"); a server that
asks it as a login question is accepted too. A job must not finish the host
(it has no terminal, and sshd refuses the change there). On the lab
(2026-12-20) sshd asked it as a login question, through keyboard-interactive:
"You are required to change your password immediately (administrator
enforced). Changing password for expired. Current password:"; the app
showed it and answered none of it, and the job named it as its reason.

The in-process tests of the check (`tests/containerlab.rs`,
`the_login_check_*`) run it against the test SSH server's two-question,
expired-password and jump-host users on every `cargo test`. The core's own
behaviour for them was already tested (`ssh_login.rs`: two prompts, a code,
an expired password, a wrong answer; `jump_hosts.rs`: a jump host asking a
code; `jobs.rs` and `file_jobs.rs`: a job naming the question); #85 only
adds the assertion that a wrong code is exactly one login attempt.

## The lab file

```yaml
timeout: 30 # seconds to wait for each answer from a device
jump_host: # optional: the containerlab server, to reach the devices through
  address: 192.0.2.10
  port: 22
  username: root
  # logs in with the SSH agent's keys (Windows OpenSSH agent or Pageant)
  # unless key_file (+ passphrase_env) or password_env is given
devices:
  - name: srl1 # letters, digits, - and _
    platform: srlinux # srlinux | ceos | frr | vtysh | ios | nxos | junos | other
    address: 172.20.30.11
    port: 22
    password_env: ENODIX_LAB_SRL_PASSWORD # or agent: true
left_out: # optional: checks this lab does not make, each with the reason
  tunnel ports: no Python with ncclient on this computer
login_nodes: # optional: logins that ask a question (#85)
  - name: pam1 # letters, digits, - and _
    kind: pam-otp # pam-otp | pam-expired | tacacs-otp | jump-otp
    address: 172.20.30.31
    # also: port, username, password_env, code (a fixed code) or otp_secret
    # (base32), question (a word of what it asks), platform, via (jump-otp)
```

`legacy_nodes` (optional) lists the [legacy SSH nodes](#legacy-ssh-nodes):
each has a `name`, a `set`, an `address` and optionally `port`, `username`
(default `enodix`) and `password_env` (default `ENODIX_LAB_PASSWORD`).

Passwords can also be written as `password:`, but keep them in environment
variables. Every check setting can be overridden per device: `username`,
`prompt` (a regular expression matched against the end of the output, with
control sequences removed), `setup` (lines sent after login), `command`,
`expect` (a regular expression), `version` (where the output of `command`
has the version, a regular expression with one group), `large_command`,
`large_min_bytes`, `size_command`, `size_output` (with `{cols}` and `{rows}`), `exit`,
`telnet` (`true` or a port), `telnet_address` (where telnet is reached
directly, not through the jump host: for the topology's cEOS, the
containerlab server's address with `telnet: 2323`), `login_prompt`,
`password_prompt`, `login_banner` (the text of the SSH login banner the
device sends, as a YAML block, `|`) and `motd` (the text the device shows
in the shell before its first prompt); both are compared line by line,
each line trimmed, blank lines left out. For the platform checks: `definition` (the built-in
platform definition jobs drive the device with, written as the host's
`platform`; `""` for none, which skips those checks), `paging_command`,
`paging_on` (the command that turns paging back on, for the pager check),
`privilege_check` with `privilege_expect`, `config_end` (a regular
expression for the configuration's last line) and `enable_secret` or
`enable_secret_env` (the profile's enable secret, for a privilege command
that asks for one). `checks` names the only checks made on an entry, by
the names in the table above; it is for a second login to a device that
is there for a few checks, like the two privilege-1 logins of the example
file.

## Platform defaults (verified on the versions above)

| Platform  | Username | Prompt             | Setup               | Command                    | Expect             | Large output                      | Size         | Exit   |
| --------- | -------- | ------------------ | ------------------- | -------------------------- | ------------------ | --------------------------------- | ------------ | ------ |
| `srlinux` | admin    | `A:srl1#`          |                     | `show version`             | `software version` | `info detail from state /`        | `bash stty size` | `quit` |
| `ceos`    | admin    | `ceos1>`/`ceos1#`  | `terminal length 0` | `show version`             | `arista`           | `show running-config all`         | `bash stty size` | `exit` |
| `frr`     | root     | ends in `$` or `#` |                     | `vtysh -c 'show version'`  | `FRRouting`        | `seq 1 100000`                    | `stty size`  | `exit` |
| `vtysh`   | vtysh    | `frr1#`            | `terminal length 0` | `show version`             | `FRRouting`        |                                   |              | `exit` |
| `ios`     | admin    | `csr1#`            | `terminal length 0` | `show version`             | `cisco ios`        | `show running-config all`         |              | `exit` |
| `nxos`    | admin    | `nxos1#`           | `terminal length 0` | `show version`             | `nx-os`            | `show running-config all`         |              | `exit` |
| `junos`   | admin    | `admin@cjunos1>`   | `set cli screen-length 0` | `show version`       | `junos`            |                                   |              | `exit` |
| `other`   | required | required           |                     | required                   | required           |                                   |              | required |

And for the platform checks (`nxos` not verified: no image yet):

| Platform  | Definition | Paging command                    | Privilege check                      | Config ends   |
| --------- | ---------- | --------------------------------- | ------------------------------------ | ------------- |
| `srlinux` | `srlinux`  | `info flat`                       |                                      | `set / ...`   |
| `ceos`    | `eos`      | `show running-config all`         | `show privilege`: level 15           | `end`         |
| `frr`     | none (root gets a shell) |                     |                                      |               |
| `vtysh`   | `frr`      | `show memory`                     |                                      | `end`         |
| `ios`     | `ios`      | `show running-config all`         | `show privilege`: level 15           | `end`         |
| `nxos`    | `nxos`     | `show running-config all`         |                                      |               |
| `junos`   | `junos`    | `show system processes extensive` |                                      | `set ...`     |

The device passwords are the images' own defaults for SR Linux, cEOS, the
CSR 1000v and cJunos Evolved (see the containerlab documentation of each
kind; `lab/configs/ceos1.cfg` sets cEOS's again, and a second login of its
own) and, for FRR (root and vtysh), whatever `ENODIX_LAB_PASSWORD` was when
the lab was deployed. Anybody who reaches the lab server reaches cEOS's
telnet with them on port 2323: deploy the lab only on a server of a private
network.

## Built-in platforms on real devices

What the platform checks found (2026-11-14), per built-in definition:

| Definition | Device                         | Paging off | Privileged mode            | Whole configuration      | Second channel on one connection |
| ---------- | ------------------------------ | ---------- | -------------------------- | ------------------------ | -------------------------------- |
| `srlinux`  | SR Linux 24.10.1               | yes (never pages) | not applicable      | yes (640 lines)          | accepted                         |
| `eos`      | cEOS 4.36.0.1F                 | yes        | yes (level 15)             | yes, ends `end`          | accepted                         |
| `frr`      | FRR 10.2.1, vtysh login shell  | yes        | not applicable             | yes, ends `end`          | accepted                         |
| `ios`      | CSR 1000v, IOS-XE 17.03.08     | yes        | yes (level 15)             | yes, ends `end`          | **refused** (`ResourceShortage`): backup on login uses a second connection (profile logins only) |
| `junos`    | cJunos Evolved 25.4R1.13-EVO   | yes        | not applicable             | yes (as `show configuration \| display set \| count`) | accepted |
| `nxos`     | not checked (no NX-OS image on the lab server) | | | | unknown |

No built-in value had to change. One job fix came out of it: SR Linux's
prompt is two lines (`--{ running }--[  ]--`, then `A:srl1#`), and the
first one ended up at the end of every kept configuration; a config
backup now drops trailing lines that match the definition's ignored lines.
Privileged mode was reached with `enable` on accounts that are already
privilege 15, which are not asked for a password.

The enable password question was checked on 2026-11-21 (#113), with a
second login at privilege 1 on cEOS and on the CSR 1000v (`labuser`, and
an enable password on the device; the entries `ceos1-enable` and
`csr1-enable` of the example file). Both devices land that login at
`name>` and ask `Password: ` after `enable`. A job answers with the
profile's enable secret and reaches level 15; from there paging off, the
config backup and the backup on login work as for the admin login (cEOS
over a second channel, the CSR over a second connection). With a wrong
secret both devices ask again (three times, then `% Bad secret` on cEOS,
`% Bad secrets` on IOS-XE); the job does not answer a second time and
fails the host with "the device refused the enable secret of the
credential profile …". No value of the `eos` or `ios` definition had to
change. A terminal session is not affected: the app never types
`enable` there.

Since #122 a privilege command that comes back, without asking, to the
very prompt it was typed at counts as privileged mode only if the device
said nothing on the way (a login privileged already: `csr1#` and `ceos1#`
say nothing to `enable`). If it said something (IOS with no enable
password: `% No password set`, staying at `csr1>`), the job fails the host
with "\"enable\" did not reach privileged mode: the device answered … and
stayed at …", and a config backup keeps nothing; a show-config that shows
only `%` lines (and IOS's `^` marker) is never kept either. A
`Password:` before the first prompt fails the host as a login question.
The command timeout now counts from the device's last output (quiet
time), and a command still showing output after 30 minutes fails. Not
yet checked on the lab devices: the admin logins (already privileged)
and the `labuser` logins (asked for the enable secret) should pass
`lab_privilege`, `lab_config_backup` and `lab_second_channel` as before,
and `labuser` on csr1 with the device's enable secret removed should fail
with `% No password set`.

Each built-in definition's file folder (#102) comes from
[Files on the lab devices](#files-on-the-lab-devices): `eos` `/mnt/flash`
(cEOS), `junos` `/var/tmp` (cJunos), `ios` `flash:` (on the CSR 1000v it
works as well as `bootflash:`), `srlinux` and `frr` none (files belong
in the login folder). Not verified: `nxos`'s `bootflash:` (no NX-OS image)
and `flash:` on physical Catalyst hardware.

Not covered yet: NX-OS (needs an n9kv image), legacy-crypto devices,
public-key logins to the devices themselves other than through the agent.

## How a job finds the end of a command

Since #136 the end of a command is the device's prompt, not text that
resembles one. A job remembers the prompt line it typed each line at.
After the line, that same line again, alone on its line, ends it once
the device has said nothing more for 300 ms (as before). A prompt that
changed counts only where a change is expected (the privilege command; a
line entering or leaving a configuration mode or renaming the device;
any line typed inside such a mode), and only as a whole line the
definition's pattern matches, after 1 s of quiet; after any other line
(a `show` command) a changed prompt needs 3 s, and after the show-config
command none counts, so a configuration is never kept cut at a line that
merely looks like a prompt. The first prompt after logging in is a line
the pattern matches whole, after 300 ms (or, for a pattern that matches
only the end of its line, after 1 s). Before, any output ending with
something the pattern matched, followed by 300 ms of quiet, was taken
for the prompt: a table line ending in `#` and a pause cut the answer.

For whoever writes a platform definition's prompt pattern: write it to
match the whole prompt line in every mode the device has (`r1>`, `r1#`,
`r1(config-if)#`, `admin@r1>`), without `^` or `$`; only the line the
prompt is on counts (the `--{ running }--[  ]--` line above SR Linux's,
or `[edit]` above Junos's, is not part of it). A pattern that matches
only the end of the line (`[>#]`) still works, but then any line ending
in `#` or `>` can pass for a changed prompt, and the first prompt waits
1 s. A device whose prompt line holds something that changes by itself
(a clock) does not suit jobs: every line would wait 3 s for a "changed"
prompt and its config backups would fail.

What to expect on the lab devices, by reading (not run yet: run
`lab_paging`, `lab_config_backup`, `lab_privilege` and
`lab_second_channel` on every device, both logins of cEOS and the CSR):
every built-in pattern matches its device's whole prompt line
(`A:srl1#`, `ceos1>`/`ceos1#`, `frr1#`, `csr1>`/`csr1#`,
`admin@cjunos1>`), and none of the checks changes mode, so every command
should end at the same line as before, taking what it took before. The
privilege step on the `labuser` logins (`ceos1>` to `ceos1#`, `csr1>` to
`csr1#`) now waits 1 s at the new prompt. What to look at if a check
fails or takes seconds per command: the job output's prompt lines.
SR Linux draws its CLI with control sequences; if its prompt line held
anything besides `A:srl1#` that changes between commands, the paging
check would slow down and the config backup would fail with "its last
line … is not the prompt … was typed at". Junos prints `{master:0}` on
the line above its prompt, which does not matter.

## Files on the lab devices

What the file transfer prototype (#96, branch `prototype/96-files`, not
merged) found on 2026-11-18, with the accounts the lab uses and the lab
configuration of step 1 (`lab/configs/csr1-files.cfg`,
`lab/configs/cjunos1-files.set`). The numbers and texts below come from the
prototype's runs. Since #108 the suite's `files` check (`lab_files`) checks
what the table says each device offers, with the app's own code; it passed
on all five devices through the jump host on 2026-11-21, on a lab deployed
that day, and reported csr1 and cjunos1 as NOT CHECKED, each with its
reason, before their settings were pasted.

| Device | SFTP | SCP | What was configured | Login lands in | Files belong in | Account needs |
| ------ | ---- | --- | ------------------- | -------------- | --------------- | ------------- |
| srl1 (SR Linux 24.10.1) | yes | yes | nothing | `/home/admin` | the login folder | the image's `admin` (no other account tried) |
| ceos1 (cEOS 4.36.0.1F) | yes | yes | nothing | `/home/admin` | `/mnt/flash` | privilege 15: at privilege 1 SFTP is accepted and closed at once, and SCP answers `% The 'scp' command is only available in privileged mode.` |
| frr1 (FRR 10.2.1 image) | yes | **no**: the image has no `scp` program (`sh: scp: not found`, exit 127) | nothing | `/root` (`/home/vtysh` for `vtysh`, whose login shell is vtysh: SFTP still works) | the login folder | any account |
| csr1 (IOS-XE 17.03.08) | **no**: accepts the subsystem, then exits 0 and closes before SFTP's first reply | yes, once turned on (`Administratively disabled.` before) | `ip scp server enable`, `ip ssh bulk-mode` | not applicable | `bootflash:` (`flash:` also works) | privilege 15: privilege 1 gets `Privilege denied.` |
| cjunos1 (cJunos Evolved 25.4R1.13) | yes, once turned on (`subsystem request failed` before) | yes | `set system services ssh sftp-server`; a route back for reaching it directly | `/var/home/admin` | `/var/tmp` | any login class: `read-only` uploads and downloads, but cannot delete (`Permission denied`) |

Every device takes a file connection while a terminal session to it is
open. csr1 has five vty lines (`line vty 0 4`); with five terminal
sessions open it closes a sixth connection before sending its SSH banner
(OpenSSH: `kex_exchange_identification: Connection closed by remote
host`). An idle file connection with no channel holds one of those lines,
and csr1 closes the whole connection once an SCP transfer ends (cjunos1
runs several on one connection). It does the same when it closes the SFTP
channel it has no server for: the connection goes with the channel, which
the app first took for a lost connection in a file job (#108; it now goes
by the channel the device closed in order). No device dropped a file connection left
idle for 21 minutes with SSH keepalives every 30 seconds.

The lab's speeds are those of virtual machines and containers on one
server, not of real devices: the unregistered CSR 1000v is held to
1 Mbit/s (`show platform hardware throughput level`), which caps its
downloads at 0.12 MB/s, and srl1 takes uploads at about 0.3 MB/s with any
tool. The prototype's comparison with OpenSSH is on #96.
