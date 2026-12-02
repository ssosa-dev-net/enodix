New

- A private key that is encrypted, with no passphrase stored in its profile,
  now asks for the passphrase over the terminal (or the Files tab) instead
  of failing. It is hidden as you type, with **Remember until the app
  closes** and **Save in the profile**; a wrong one asks again, up to three
  tries. Jobs and file jobs leave such a host out of pre-flight with that
  reason, unless the passphrase was given in this run of the app [121].
