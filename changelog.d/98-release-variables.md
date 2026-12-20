Security

- The app honours `ENODIX_CREDENTIAL_STORE` and `ENODIX_WEB_LINKS_TO` only
  when it is started with `--smoke`, the test runs' switch, and every window
  then shows a banner saying it is a test run. Set without it, they are
  ignored, with a warning printed on standard error (a Windows release
  build has no console to show it). `ENODIX_UPDATE_ENDPOINT` is
  honoured only for an `https://` address or one on this computer; any
  other value is ignored with a warning, and the release's own update
  address is asked, so a bad value no longer turns the update check off.
  `ENODIX_DATA_DIR` is unchanged and now documented as the switch for a
  portable install or separate profiles [98].
