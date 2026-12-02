New

- **Keepalive** settings for SSH hosts and folders: `keepalive` (seconds, or
  `off`) and `keepalive_max` (how many may go unanswered), inherited like the
  other settings. Without them nothing changes: one keepalive per connect
  timeout, two unanswered [111].
- **Anti-idle** for devices that log you out after a while without input:
  `anti_idle` (after so many seconds without you typing, or `off`) sends the device something it
  does not show (an SSH request that asks for no answer, a telnet NOP), or the
  text in `anti_idle_send`, typed into the device and never sent to a session
  in the multi-send group [111].
