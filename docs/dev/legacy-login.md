# Tunnels that log in for a script

How a Python script reaches a device whose SSH algorithms the Python libraries no
longer have ([#667](https://github.com/ssosa-dev-net/enodix/issues/667)), and why
it is built this way. For users: [Legacy
crypto](../guide/legacy-crypto.md#python-scripts) and [Security and
trust](../trust.md#tunnels-that-log-in-to-the-device).

## How it works

```
script -- modern SSH, one-time login --> 127.0.0.1 (enodix) -- the host's own SSH, saved login --> device
```

`enodix-cli tunnel --legacy-login`, or the app for its script jobs, opens a small SSH
server on `127.0.0.1` for each host with Legacy crypto on
(`crates/core/src/tunnel/login.rs`). When the script connects and shows the login
made for it, enodix logs in to the device as a job does, and passes the script's
session channels on, message by message. Two SSH connections, so enodix sees the
plain text in memory.

## What is protected, and from whom

| Who | What they could want | What stops it |
| --- | --- | --- |
| Someone between this computer and the device | To pose as the device and take the password | The device's key must be one the app trusts. An unknown, changed or revoked key is refused before a login is sent |
| The same, who can break the outdated algorithms | To read or change the session | Nothing. That is what Legacy crypto means, and it is no worse than a terminal to that host. The script's output names the algorithms |
| Another user of the computer | To use the port to a device that is logged in to | A username and password of at least 128 random bits for each host and run, compared in constant time. The device is not contacted before they are right. Three wrong ones end a connection, and 30 s without one |
| Another user, who takes the port once the tunnel is gone | To get that login, or answer the script | A host key made for each run and kept in memory only. The library checks it before it sends anything. On Windows the port is bound so that nobody can share it |
| Another program of the same user | The same | The login is in no argument, variable or file. A program that reads this user's memory is outside what enodix protects against already |
| The workspace, changed meanwhile (a pull, the script itself) | To send the login elsewhere | The address, port, jump hosts, proxy, profile and Legacy crypto must be those the job was planned with, also for hosts reached directly |
| The script | More than its job was given | The app opens ports only for the job's hosts and its token. What the app refuses, `enodix-cli` does not do in its place, as long as the script leaves the job's variables alone. It runs as the user, and can start `enodix-cli` as the user could |

## Rules it keeps

- **Policy.** `legacy_crypto: forbidden` and `script_tunnels: forbidden` each close it, and
  both are asked again for each connection.
- **Nothing is asked and nothing is trusted** on the user's behalf.
- **Never around a jump host or proxy.** The target comes from
  `Profiles::profile_target`, with both in it.
- **Lockouts.** One connection of the script is one device login. Passwords go through
  the login gate, in one run for all the hosts of the request. A host that
  refused is not tried again while the tunnels are open.
- **It ends with its user.** A device login ends when the script's connection does,
  when the tunnels close, and, if it is still under way, when the vault locks. What is
  connected at a lock goes on, as in a session.
- **What was sent still arrives.** When the device ends the connection, the script gets
  all that came before, however slowly it reads, unless it stops reading for a minute. When the script
  leaves, the device gets what was sent last, until it has taken nothing for 5 seconds. What it did not take is
  reported. So is a device that takes nothing for five minutes while more waits for it than there is
  room for: the script's connection is cut then, as it may have left without that showing.
- **Neither side can stop the other.** What the device sends is taken at once and
  counted. A script that does not read loses its connection when too much waits.
- **Session channels only.** Forwards of every kind, X11, the agent and environment
  variables are refused, and the device can open no channel.

## Choices

1. **On by default in Nornir**, where Legacy crypto is on. Most such hosts failed
   before. A host reached directly keeps its own `hostname` and `port`, so
   that whatever else a script does with it is unchanged. Only the plugins that check
   host keys are led to the tunnel. Behind a jump host there is one port for the
   device, and it takes only the login made for the run: a script that connects there with a
   library of its own and the device's login has to turn `legacy_login` off.
2. **One device login for each connection**, not one shared: old devices allow few
   channels, and libraries expect a connection of their own.
3. **A refused login reads as one.** The library's login is answered only after the
   device has answered. Any other failure takes the login and refuses the channel, so that
   it does not look like a wrong password.
4. **An option on the command line.** Without `--legacy-login` the output is as
   before. The Python package passes it only when the export says a host needs it, so an
   older `enodix-cli` never sees it.
5. **Not an older Paramiko.** It would bring back the algorithms for every host of
   every script, and miss later security fixes.

6. **When sockets run out**, hosts behind a jump host come first, as they have no other way.
   The others are left to the script, with the reason. Some sockets, up to 64, are kept for
   the connections.

## Limits

- No session log is written.
- The Nornir plugin still fetches the device's own login into the script's process, for the
  enable secret and for the plugins that connect by themselves.
- A library that types the username and password again in the terminal types those
  of the run.
- Hosts trusted only through a certificate authority get none, as with any
  tunnel.
- The tests use devices that offer only SHA-1 and CBC. DSA host keys, 1024-bit groups on
  slow hardware and the way a real device ends its sessions need a real one.
