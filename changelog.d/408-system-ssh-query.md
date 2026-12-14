Fixed

- Open with the system ssh could still leave out the outdated algorithms
  when the client was slow to start (an antivirus scanning it, a cold disk)
  and did not say what it supports within 10 seconds; the device then
  refused it with no word about why. The client now gets 30 seconds the
  first time, its answer is kept until the app closes or the client
  changes, and when it still cannot be asked the tab says so in plain words
  before the client starts [408].
