Security

- A vault file asking its key derivation for more than 1 GiB of memory,
  10 passes or 8 lanes is refused as damaged before any work (it was 4 GiB
  and 16), and so is a vault file larger than 16 MiB, before it is read:
  an altered or replaced file can no longer make unlocking take minutes
  or most of the computer's memory. `enodix-cli` says so before it asks
  for the master password. The app writes 64 MiB, 3 passes and 4 lanes
  [98].
