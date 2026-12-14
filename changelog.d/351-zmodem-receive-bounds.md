Security

- A ZMODEM receive now has limits on what a device can write. It takes up
  to 100 files and 1 GiB, then asks before it takes more. It skips a file
  when the disk would not keep 16 MiB free. When a device that states no
  size goes past the total, the receive stops and removes the part file,
  even with resume ticked. A file that ends short of the size the device
  stated is no longer saved as complete: it is kept as a part file (with
  resume) or removed, and the result says so. Every skipped file is
  counted, not only the first hundred. ZMODEM, the TFTP server and the
  Files tab now share one set of rules for file names, so a name made of
  blank-looking characters is refused everywhere [351].
