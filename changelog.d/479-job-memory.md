Fixed

- A job on many hosts at once takes much less memory. Every host prepared the
  patterns of its platform (the prompt, the pager, the error lines) for
  itself; now the hosts of one platform share them. With 50 hosts at once
  that is about 30 MB less [479].
