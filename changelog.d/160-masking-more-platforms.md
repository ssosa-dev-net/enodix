Security

- Masked configurations no longer show secrets of platforms that are not built
  in, in the forms their manuals describe: Cisco ASA (`failover key`, the key
  of an `aaa-server` host, `logging ftp-server` and more), IOS-XR (SNMP hosts
  under `snmp-server vrf`, HSRP and VRRP keys), FortiOS (SNMP community names),
  PAN-OS (SNMPv3 passwords, trap communities), AOS-CX and RouterOS (values such
  as `auth-key=`, and any secret on a line that the export breaks with `\`).
  An HSRP key in clear text on NX-OS is masked now too. This was checked
  against the manuals, not on devices. If you added one of these platforms and
  use the git store, look for such secrets in what is already committed [160].
