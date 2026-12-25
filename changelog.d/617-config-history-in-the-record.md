New

- **Check the logs** and `enodix-cli logs check` now also compare the versions in
  the config history with the record beside the logs, and name one that was
  changed or deleted on disk by anything but the app. Versions kept from now on
  are covered; what a host's retention settings delete, and what moves with a
  host that is renamed, is recorded and nothing wrong [617].
