New

- A temporary TFTP server, for devices that can only fetch a file (an
  image, a config) or send one with `copy running-config tftp:`. **TFTP
  server** in the palette starts it by hand, for one folder, on an address
  of this computer (the one facing an open session's device is offered
  first), for 30 minutes unless you choose otherwise (2 hours at most). By
  default it is read only and answers only the devices of the open
  sessions; other addresses get no reply. Uploads, if you allow them, never
  replace a file (`name (2)`), are capped at 64 MB each and 1 GB and 200
  files in all, and are kept as `.enodix-partial` files until whole. Names outside the
  folder, links and Windows device names are refused, requests are
  rate-limited, and every request is logged in its panel. It shows in the
  status line with **Stop** for as long as it listens, and nothing in a
  workspace or a job can start it. The trust page says what it opens
  [137].
