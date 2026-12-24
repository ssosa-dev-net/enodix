New

- The command guard also asks before `switchport trunk allowed vlan` with a
  number or `none` on IOS, NX-OS and EOS, also when shortened
  (`sw tr al vl 10`): without `add` it replaces the whole list, and every
  other VLAN stops. The question says so. With `add`, `remove`, `except` or
  `all` nothing is asked. A job that sends such a line now needs your yes to
  it before it starts; a schedule and `enodix-cli run` leave the host out
  unless guarded lines are allowed [541].

Changed

- In a guarded command of your own, `<number>` now stands only for a word that
  begins with a digit, such as `10` or `10,20-30`. Until now it stood for any
  word, as every other name in angle brackets still does [541].
