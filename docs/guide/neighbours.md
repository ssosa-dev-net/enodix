# Neighbours

enodix can ask your devices what is connected to which port, over LLDP and
CDP, and list it. From the list you can add devices the workspace does not
have yet as hosts. A search never does that for you: **nothing is added,
moved or changed in the workspace until you choose the devices and the folder
and press Add.**

## Search for neighbours

A search is a [job](jobs.md), so it works the same way: pick the hosts, read
the pre-flight list, confirm any production hosts, start.

- Right-click a folder, a host or several selected hosts in the Hosts view, or
  open the details sheet, and choose **More jobs**, **Find neighbours…**.
- Or press **Ctrl+K**, choose **Neighbours**, pick a folder and press **Find
  neighbours…**.

Each host logs in with its own credential profile and is sent commands that
only show something. The pre-flight list shows them before anything connects
(**Show lines**). They are part of the app: a workspace cannot change them.

| Platform  | What it is asked                                               | Protocols |
| --------- | -------------------------------------------------------------- | --------- |
| `ios`     | `show lldp neighbors detail`, `show cdp neighbors detail`      | LLDP, CDP |
| `eos`     | `show lldp neighbors detail \| json`                           | LLDP      |
| `junos`   | `show lldp neighbors \| display json`                          | LLDP      |
| `srlinux` | `info from state system lldp interface * neighbor * \| as json` | LLDP     |
| `nxos`    | as `ios`; written from the documentation, not tried on a device | LLDP, CDP |

A platform of your own that has one of these names among its `other_names` is
asked the same. Hosts of any other platform are skipped, with that reason.
FRR is among them: it speaks neither protocol itself.

A device lists only what it hears. LLDP and CDP must be on at both ends of a
cable, and enodix does not switch them on. If one of the two is off or refused
on an `ios` device, the other still counts, and the list says what was not
answered.

## The list

**Neighbours** opens as a tab when you press **Show the neighbours** at the end
of a search, or from the palette (**Ctrl+K**). Each row is one end of a cable:
the host and its port, the neighbour, its port and address, and over which
protocol it was heard. If you searched both ends, the cable has two rows. The
last column says whether the workspace has the neighbour:

- **a host's name**: it is that host. Its serial number is the same, or its
  address or its name is and nothing speaks against it. A name counts with or
  without its domain.
- **May be …**: something fits and something does not (the same name with
  another address, say), or it fits more than one host. The list says what,
  and does not offer to add it.
- **No**: nothing in the workspace fits.

The field above the list filters it by any of these, and the choice beside it
shows only what is missing or uncertain. Hover over a neighbour to read how it
describes itself.

The list keeps the last answer of each host. A host that could not be asked
again keeps its old rows, and the line above the list says why and how old they
are. Renaming or moving a host takes its rows along. **Search again…** plans a
search of the same hosts, and **Clear list…** forgets them all; the workspace
stays as it is.

## Add neighbours as hosts

1. Tick the neighbours to add. Only those with **No** can be ticked.
2. Press **Add … as hosts…**.
3. Choose the folder. Check each name, address and platform; they are filled in
   from what the device says, without the domain, and can be changed. **Leave
   out** takes one off.
4. The last column shows the file each host gets. It also says what is wrong
   with one, or that another host has the same name or address already. The
   line below names the credential profile the hosts take from the folder.
5. Press **Add**.

Only new files are written. A file that is there already is never changed, and
if the workspace changed since you looked, nothing is written until you have
seen it again.

**Check an address before you connect to it.** Neither LLDP nor CDP proves who
is speaking: anybody with a cable to one of your ports can claim any name and
address. A host you add takes the folder's credential profile, so a connection
to it sends that login to the address. The host key question at the first
connection is where you can still tell. A Cisco device whose answer holds more
neighbours than it counts itself is not believed at all: one of them wrote a
text that looks like another.

## Refresh by itself

Off unless you turn it on: **Preferences** (**Ctrl+,**), **Neighbour list**,
**Refresh by itself**, from every 4 hours to every 7 days. While the app is open
it then logs in again to hosts you have searched and renews the list.

- It changes the list only, never the workspace.
- It is a setting of this computer, not of a workspace, so a workspace you get
  from somebody else cannot turn it on.
- It asks only hosts you searched yourself at least once, and only while they
  are reached, logged in to and asked in the same way as then. After a change,
  search the host yourself once.
- Production hosts are left out. So are hosts that would need an answer from you.
- A password that a host refused is not sent again until you change it or run a
  search yourself.
- Each refresh is kept among the past runs of the **Jobs** view as
  **Automatic neighbour refresh**.

## Limits

- `junos` is asked for the brief list, which has no management addresses: type
  the address when you add such a neighbour.
- Only devices that a host of the workspace hears are found. enodix does not
  scan networks, and it does not go on from a neighbour to the neighbour's own
  neighbours: add it first, then search it.
- At most 4000 neighbours are kept of one host.
- A search cannot be saved as a job or put on a schedule.
- The list is kept on this computer, outside the workspace and unencrypted
  ([what is stored where](../trust.md#what-is-encrypted-and-what-is-not)).
- There is no drawn map yet.
