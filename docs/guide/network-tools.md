# Network tools

Ping, traceroute, a subnet calculator and a MAC vendor lookup, in one tab
beside your terminals. None of them needs administrator rights, a program to
install or a website, and none runs until you start it.

## Open them

- **For a host**: right-click it in the tree and choose **Ping** or
  **Traceroute**, or use **Open** in its details sheet. The palette (Ctrl+K)
  has both for the selected host.
- **For anything else**: the palette's **Ping an address**, **Traceroute to an
  address**, **Subnet calculator** and **MAC vendor lookup**.

The four buttons at the top of the tab change the tool; each keeps what it
shows. The tab opens in the main window, and closing it stops what runs in it.

## Ping and traceroute

Choosing one for a host starts it at once. For an address or a name you type,
press **Ping** or **Trace**. Both take IPv4 and IPv6; **Use** says which one a
name with both should go to.

- **Ping** sends one packet a second, five of them unless you say otherwise (up
  to 1,000, or **Until stopped**), and waits up to two seconds for each answer before the next. Above
  the list are how many were lost and the fastest, average and slowest time.
- **Traceroute** tries each hop three times, up to 30 hops, and shows who
  answered and how fast. Many routers never answer; that alone is no fault.
  It shows addresses only, not the names behind them.

Where a router answers in the device's place, the tab names the router and says
what it said, for example that there is no route or that a filter forbids it.

### What the answer means

**They go from your own computer, straight to the address.** A session may go
another way. For a host behind a jump host, a proxy or a proxy command, or on
a serial console, the tab says so and waits: nothing is sent until you press
**Ping anyway** or **Trace anyway**. No answer then says little about the
device, and an answer can come from another device that has the same address in
your own network.

Enodix never calls a host down. Many devices and firewalls drop pings, so "no
answer" means only that nothing came back.

### On Linux

Ping uses the kernel's own ping sockets, which most distributions allow for
every user. Where yours does not, the tab says so, and an administrator can
allow it with:

    sudo sysctl -w net.ipv4.ping_group_range="0 2147483647"

That lasts until the next restart; put the setting in a file in `/etc/sysctl.d/`
to keep it. It covers IPv6 too. Traceroute works without it: it then sends UDP
packets instead.

## Subnet calculator

Type a network in any of these ways: `10.1.2.0/24`, `10.1.2.3 255.255.255.0`,
`10.1.2.3 0.0.0.255` or `2001:db8::/48`. It works as you type and shows the
network, its mask and wildcard mask, the first and last address, the broadcast
address and how many addresses devices can use. Opened for a host, it starts
from the host's address.

In a mask's place, `0.0.0.0` and `255.255.255.255` are masks, not wildcard masks.

**Split into networks of this prefix length** lists the smaller networks inside
it, the first 256 of them.

## MAC vendor lookup

Paste one MAC address, or a whole `show mac address-table`: every address in it
(up to 1,000) is listed with the company its block is registered to, in the
usual form and in Cisco's. The first three bytes alone are enough. Addresses that say more
are explained: an HSRP or VRRP virtual router, a multicast group, or an address
that a phone or a virtual machine made up for itself and that has no maker.

The list of companies is the public one of the IEEE, which hands the blocks out.
**It ships inside the app, and nothing you paste leaves your computer.** The tab
shows the date of the list; each release brings a new one.

## Limits

- Ping cannot set the packet size or the "do not fragment" bit.
- The tab opens in the main window only, and `enodix-cli` has none of the tools.
- Ping and traceroute work on Windows and Linux only.
