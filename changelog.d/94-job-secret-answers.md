Security

- A kept job run no longer holds the answers to secret-named variables
  (password, secret, key, token, community...) in its `run.yaml`, and where a
  device echoes the line that held one, or an error message quotes it ("no
  prompt after ..."), it is kept as `********`; nothing else in the output is
  searched or rewritten. Run again asks for them. The first start of this version removes such answers from the runs
  already kept (those lines of `run.yaml`, and the answer where its failure reasons quote
  it, when that is certain; output files are not rewritten) and says how many [94].
