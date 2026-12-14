Fixed

- NetBox and Nautobot sync: an update now clears the tags, text fields and
  custom fields the system cleared and keeps the ones you added yourself, a
  renamed device is reported and followed with `--rename`, and
  `apply --expect-digest` writes only what the preview showed. A synced host
  moved out of the sync's folder is found instead of created again, and
  every text from the system is screened for hidden characters [360].
