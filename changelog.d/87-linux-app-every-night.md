For contributors

- The Nightly workflow builds the Linux packages, installs the .deb and drives the
  app in an XFCE session (`npm run test:linux-desktop -- --desktop xfce`). The
  check follows the app again: its last run on record was with 0.4.1 [87].
- The Linux desktop check opens a device that offers only `hmac-md5`: the app
  must refuse it and offer the system ssh tab, and that tab must log in [82].
