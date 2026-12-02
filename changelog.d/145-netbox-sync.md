New

- `enodix-cli netbox preview` and `apply` read the devices of a NetBox or
  Nautobot and write them as host files, one way: the site is the folder,
  and the name, primary IP address, platform, role, rack, tags and custom
  fields become the host's. The API token is a named secret, the preview
  writes nothing, and hosts whose device is gone are listed and never
  deleted. The preview says which existing hosts `--update` would rewrite
  [145].
