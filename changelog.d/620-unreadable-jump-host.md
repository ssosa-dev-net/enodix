Security

- A host whose jump host, proxy or proxy command is set in a `_folder.yaml`
  but cannot be read (`jump_host: [bastion.yaml]`, or a file with the marks a
  git merge leaves) is no longer connected to directly, around it. Sessions,
  reconnects, Files tabs, port forwards, jobs, tunnels, `enodix-cli` and the
  Python package refuse it until the file is put right, and say which file it
  is. The serial console still works, and so does a host or a nearer folder
  with a jump host or proxy of its own [620].

New

- A key in a host file or a `_folder.yaml` that is nearly one the app knows,
  such as `enviroment`, is listed among the workspace's problems with the key
  it looks like. It was ignored without a word. The file loads as before
  [620].
- `enodix-cli inventory` gives each host a `way_error`: why nothing should
  connect to its address [620].
