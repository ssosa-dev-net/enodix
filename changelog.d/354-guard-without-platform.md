Changed

- A host with no platform, or one on a platform your workspace defines,
  is now also asked about every built-in platform's `erase`, `format`,
  `reload` and `write` commands, such as `erase /all nvram:` and
  `erase flash:`. The guide now lists plainly what the command guard does
  not see, and says its short forms were not checked on devices [354].
