Fixed

- A device whose only modern SSH key exchanges use the NIST curves, such as
  IOS-XE 17.3, can copy to and from the app's temporary SFTP server. The server
  still takes no outdated algorithm, and its log now says so when a device
  offers no other. It no longer signs with SHA-1
  (`ssh-rsa`) for a device that takes nothing newer [527].
