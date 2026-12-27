# Configuration checks

You write down what the configurations of your devices must have and must not
have, and enodix checks the latest [backup](config-backups.md) of each host
against it: which switches lack your NTP servers, which access ports have no
BPDU guard, where telnet is still allowed. **Nothing connects to a device and
nothing is changed on one.** A check reads the backups on this computer.

The rules are yours. enodix brings a few examples to start from, but checks
nothing until you save a rule.

## Make a rule

1. Open the **Backups** view and press **Configuration checks**, or press
   **Ctrl+K** and choose it there.
2. Press **New rule…** and pick an example, or **Empty rule**.
3. Say which hosts it is for: every host, a folder with everything below it,
   or a saved filter.
4. Tick the platforms and write the lines, one per row:
   - **Must have**: each of these lines has to be there.
   - **Must not have**: none of these may be there.
   - **Nothing else like**: a line like this has to be one of those under
     **Must have**. With `ntp server *` here, any NTP server you did not list
     is found.
5. Press **Try it** to see what the rule finds before you save it.
6. Press **Save**.

The same setting is written differently on each platform. **Add other
platforms** adds the lines for them to the same rule. A host whose platform the
rule has no lines for is **not checked**, and listed as such.

### How a line is written

Write the line as it is in the configuration, without the spaces in front of
it. The whole line has to match; capital letters make no difference.

| You write                 | It matches                                             |
| ------------------------- | ------------------------------------------------------ |
| `ip http server`          | that line only, not `no ip http server`                |
| `ntp server 10.0.0.1 *`   | with any words after it, or none                       |
| `ntp server * 10.0.0.1 *` | also with words between, such as `vrf MGMT`            |
| `ntp server 10.0.0.*`     | any text in place of the `*`, within the word          |

### Only in some blocks

For a rule about each interface, or each `line vty`, unfold **Only in some
blocks, or on some conditions**:

- **Check each block that starts with** `interface *`: each interface, with the
  lines indented below it, is checked by itself.
- **Only where there is** `switchport mode access`: other interfaces are left
  alone.
- **But not where there is** `shutdown`: so are those that are shut down.

Without a block, both conditions are about the whole configuration.

## What the checks found

Each rule shows how many hosts failed, passed, were not checked and are
exceptions. Click it for the hosts:

- **Failed**, with each line that is wrong or missing. **line 412** opens the
  backup at that line. Secrets in the lines shown are
  [masked](config-backups.md#mask-secrets).
- **Not checked**, with the reason: no backup yet, no platform set, or nothing
  there that the rule is about. These never count as passed.
- **Exceptions**: hosts you left out. **Make an exception…** on a host that
  failed asks for the reason and keeps it with the rule.
- **Passed**.

Beside each host is when its backup was made. A check knows nothing newer than
that, so [back up on a schedule](jobs.md#schedules) to keep it useful.

Untick a rule to turn it off and keep it. **Save as CSV…** writes every result
to a file for a spreadsheet or a report.

### After a backup

The checks are made again after every backup. A finished backup job says which
of its hosts fail a rule since that backup and did not fail it with the version
before, which is what you want to know after a change. The list marks them
**new**. The **Backups** view shows how many hosts fail in all.

For a scheduled backup nobody watches, run
[`enodix-cli check`](cli.md#check-configurations) after it: it ends with 1 when
a host fails.

## The file

The rules are in `_checks.yaml` at the top of the workspace, so a team shares
them and git shows who changed which.

```yaml
NTP servers:
  why: Logs can only be compared when the clocks agree # optional
  ios, nxos: # platforms, by name or other name
    must_have: # one line, or a list
      - ntp server * 10.0.0.1 *
      - ntp server * 10.0.0.2 *
    nothing_else: ntp server *
  junos:
    must_have:
      - set system ntp server 10.0.0.1 *
      - set system ntp server 10.0.0.2 *

BPDU guard on access ports:
  folder: Europe/Madrid # or `filter:`, the name of a saved filter
  except:
    Europe/Madrid/lab-sw1.yaml: Lab switch, ports change every day
  ios:
    each: interface *
    when: switchport mode access
    unless: shutdown
    must_have: spanning-tree bpduguard enable

No web server:
  enabled: false # turned off, and kept
  ios:
    must_not_have: ip http server
```

A line that starts with a `*` needs quotes in the file (`'* 10.0.0.1'`). The
window writes them for you.

A rule with a mistake in it is left out and listed under
[problems](inventory.md#problems-in-files). When you rename or move a host or a
folder in enodix, the rules that name it follow.

## Limits

- A rule compares text. It does not know that `ge-0/0/1` is up, that two access
  lists mean the same, or what a default is: some platforms do not show a
  setting that has its default value. Look at a real backup when you write a
  rule, and use **Try it**.
- **Check each block** needs a configuration with indented blocks, as `ios`,
  `eos`, `nxos` and `frr` show it. The built-in `junos` backup has a whole
  setting on each line (`set interfaces …`): write such a line in full. A rule
  with a block is **not checked** there. Lines under a Junos `deactivate`
  count as not there.
- Order does not count, so a rule cannot say that one entry of an access list
  comes before another.
- Up to 50 findings are listed for a host and a rule; the rest are counted.
