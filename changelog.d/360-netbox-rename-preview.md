Changed

- `enodix-cli netbox apply` without `--rename` lists the hosts whose device
  has another name in NetBox or Nautobot now: each on standard error as
  `r1 would be renamed r1-new (run with --rename)`, counted in the summary,
  and in its JSON as `would_rename`. The preview says the same in those
  words. Renames are still followed only with `--update --rename` [360].
