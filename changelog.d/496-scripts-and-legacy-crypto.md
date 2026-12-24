New

- Pre-flight of a script job and of **Fill in from devices** names the hosts
  that have Legacy crypto on: the Python libraries cannot reach a device that
  needs outdated algorithms. The guides say what to use instead [496].
- Where your organisation's policy forbids outdated algorithms, the Nornir
  inventory and **Fill in from devices** have Paramiko, Netmiko and NAPALM's
  Netmiko drivers leave them out as well. Scripts that connect without Nornir
  can use `enodix.disabled_algorithms()` [496].
