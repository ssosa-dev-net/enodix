New

- The command guard also asks before `switchport trunk allowed vlan` with a
  number or `none` on IOS, NX-OS and EOS, also when shortened (`sw tr al vl
10`): without `add` it replaces the whole list, and every other VLAN stops.
  The question says so. With `add`, `remove`, `except` or `all` nothing is
  asked. A job or a schedule that sends such a line now needs your yes to
  guarded lines, or its hosts are left out [541].
- A guarded command of your own can say `<number>` for a word that begins with
  a digit, such as `10` or `10,20-30`. Until now `<number>` stood for any word,
  as every other name in angle brackets still does [541].
