For contributors

- The Linux CI job installs `lrzsz` and `socat` and runs the XMODEM and YMODEM
  interoperability test against the real `sx`, `rx`, `sb` and `rb`, which now
  also covers a cancel from either side, files whose last block is padded
  and YMODEM files that are empty, one block long or made of or ending in
  0x1A bytes [75].
