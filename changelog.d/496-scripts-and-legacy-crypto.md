New

- Pre-flight of a script job and of **Fill in from devices** names the hosts
  that have Legacy crypto on: the Python libraries cannot reach a device that
  has only SHA-1 key exchanges or `ssh-rsa` host keys. The guides say what to use instead [496].
- Where your organisation's policy forbids outdated algorithms, the Nornir
  inventory and **Fill in from devices** have Paramiko, Netmiko and the NAPALM
  drivers that go through Netmiko leave them out as well. Scripts that connect in
  another way can use `enodix.disabled_algorithms()` [496].
