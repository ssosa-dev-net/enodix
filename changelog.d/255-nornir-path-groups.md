Changed

- The Nornir import with **Keep groups as folders** reads a group named by
  its path below its parent group (`Madrid/Lab` whose parent is `Madrid`)
  as the folder `Lab` in `Madrid`, so the groups the Python package gives
  a workspace's folders come back as those folders. Any other group name
  with a `/` is still refused as a folder. When two groups make one folder
  (`Lab` and `lab`, or `Lab` and `Madrid/Lab` both below `Madrid`), the
  import's report now names the second group [255].
