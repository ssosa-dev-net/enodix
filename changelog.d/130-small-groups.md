Changed

- A device whose Diffie-Hellman group exchange sends too small a group is
  reached when it also offers a fixed group the session takes: the session
  still refuses the small group, and connects once more without the group
  exchange. That is `diffie-hellman-group14-sha256` or stronger, or
  `diffie-hellman-group14-sha1` with **Legacy crypto** on. With the switch
  off, the message now says so when turning it on would help this way. No
  login is tried on the first connection [130].
