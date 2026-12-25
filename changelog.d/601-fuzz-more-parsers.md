Fixed

- The Nornir and Ansible imports refuse a file nested very deep at once. One of
  a few hundred kilobytes held the import up for minutes. Some workspace and
  policy files could get past the same check [601].
- The import of an SSH config with thousands of names on one `Host` line takes
  no time. 16 KB of names took seconds [601].
- A byte order mark at the start of a later line of `known_hosts`, as in a file
  put together from several, no longer hides that line, also one that says a key
  is revoked. The same holds for the file of trusted certificates [601].
- Remembering a host's new key no longer makes another host trusted by accident.
  It could where the two share a line of `known_hosts` with a byte order mark
  before the other's name, and for a line with a blank before such a mark [601].

For contributors

- The answers of a proxy, the requests to the temporary TFTP and FTP servers,
  workspace files, the importers' files and the known host keys and
  certificates have fuzz targets as well, which the nightly workflow runs
  [601].
