Fixed

- The Nornir and Ansible imports refuse a file nested very deep at once. One of
  a few hundred kilobytes held the import up for minutes [601].
- A `known_hosts` file put together from files that each begin with a byte
  order mark is read whole. The line after such a mark was passed over, also
  one that says a key is revoked. The same holds for the file of trusted
  certificates [601].

For contributors

- The answers of a proxy, the requests to the temporary TFTP and FTP servers,
  workspace files, the importers' files and the known host keys and
  certificates have fuzz targets as well, which the nightly workflow runs
  [601].
