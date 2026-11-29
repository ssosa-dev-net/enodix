For contributors

- The Linux CI job installs `lrzsz` and `socat` and runs the XMODEM and YMODEM
  interoperability test against the real `sx`, `rx`, `sb` and `rb`, which now
  also covers a cancel from either side and files whose last block is padded
  [75].
