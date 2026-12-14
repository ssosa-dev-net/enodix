Security

- The TFTP server limited to the open sessions now answers each device at
  the address this computer's connection to it is connected to, and looks
  up no name. A session through a jump host, a proxy or the system's ssh
  client answers nothing by itself: the panel says so, and you can type
  the addresses to answer. A request nobody answers holds its place for
  3 seconds at most, and a newer request from the same address replaces
  it, so forged requests no longer keep a device out. A port closed on a
  device no longer counts towards ending the server, and the server stops
  when the computer sleeps or its clock jumps, its time limit counting on
  the wall clock too [352].
