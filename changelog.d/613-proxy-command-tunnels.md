Fixed

- A tunnel for a Python script that goes through a proxy command no longer
  cuts off an answer when the script ends its sending half first. If the
  command fails in the middle (`ssh -W` loses its bastion, say), the script
  sees a connection reset, not an ordinary end, and the tunnel says how the
  command ended [613].
