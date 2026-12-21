For contributors

- The core can hand a running script job the live sessions the user grants
  it for that run, over the credential agent's channel and only with the
  job's token: each line goes through the paste's gates (the command guard,
  the production question, the paste preferences), control characters are
  refused, the multi-send group never gets one, and the user's typing takes
  the session back. The headless binary and the Python package do not use
  it yet [161].
