Security

- Masked configurations no longer show secrets of six more platforms that are
  not built in, in the forms their manuals describe: Check Point Gaia
  (`auth-pass-phrase`, `authtype simple`), Huawei VRP (routing and SNMPv3
  keys after `authentication-mode`, SNMP trap hosts), ArubaOS-Switch (`encrypted-key`,
  `key-value`), VyOS (`md5-key`), Cumulus with NVUE (SNMP communities and keys,
  also in YAML) and SONiC (`config_db.json`). This was checked against the
  manuals, not on devices. If you added one of these platforms and use the git
  store, look for such secrets in what is already committed [160].
