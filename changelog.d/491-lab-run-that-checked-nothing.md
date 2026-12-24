For contributors

- `npm run test:lab` fails when no lab is configured and when a check ran on
  no device; the lab file's new `left_out` names the checks a lab does not
  make, with the reason. Each run writes a result file with the commit, the
  date, the devices with their versions and what became of each check. The
  release guide asks for such a run on the commit to be tagged when sessions,
  logins, jobs or file transfers have changed, or for release notes that say
  there was none [491].
