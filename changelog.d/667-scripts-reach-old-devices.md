New

- Python scripts reach devices that need Legacy crypto. The Python libraries no
  longer have the outdated algorithms, so for the hosts with Legacy crypto on
  enodix logs in to the device itself, with the saved login and the host key you
  trusted, and passes the session on to Netmiko, scrapli or NAPALM. Scripts that
  use the enodix inventory for Nornir with Netmiko, scrapli or NAPALM need no
  change (one that connects to such a host behind a jump host with another library
  sets `legacy_login: False`), and **Fill in from devices**
  does it for Cisco IOS, NX-OS over SSH and Arista EOS. Other scripts ask with
  `enodix.tunnels(..., legacy_login=True)`, or `enodix-cli tunnel --legacy-login`
  [667].
