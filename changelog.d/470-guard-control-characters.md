Security

- The command guard asks about a command between two control characters. In
  the text of a key you mapped, `x^Oreload^Oy` ran `reload` with no question
  outside production, as `^O` runs the line in a shell; in a paste the card
  did not name it [470].
- The command guard asks about a command that a tab completes. In a Linux
  shell a pasted `rebo`, tab and Enter ran `reboot` with no question. A
  command guarded in full (`reboot`, `poweroff`, `halt`, `systemctl reboot`)
  now counts from three letters on when a tab ends it. An anti-idle text or a
  break sequence that does either is never sent [470].

Fixed

- Pasting a line full of control characters, such as a binary file by
  mistake, no longer freezes the window: 48 KB took two seconds to check, and
  a few hundred would have taken gigabytes of memory [470].
