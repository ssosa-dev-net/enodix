Changed

- A session that reconnects by itself, with its login in a secret manager,
  asks the manager only once the device answers. Before, each try could show
  you a prompt while the device was still down, and one that nobody answered
  ended the tries. A first connection, a reconnect by hand and jobs ask as
  before. When a jump host's own login is in the manager, that one is still
  asked for while the device behind it is down [468].
