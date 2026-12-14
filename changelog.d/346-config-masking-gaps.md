Security

- Masked configurations (the git store and masked copies) no longer let
  through private keys and certificates spread over several lines, EOS
  type `8a` keys, SNMP communities of a host in a VRF, passwords with
  spaces, HSRP and VRRP authentication, MACsec and WireGuard keys,
  SR Linux `$aes1$` secrets or a password in a URL. A check after the rules
  masks any value still left after a secret word, and the git store's
  result names those lines as "may hold a secret". A platform definition
  can add its own patterns with `secret_patterns` [346].
