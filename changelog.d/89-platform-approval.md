Security

- A workspace alone can no longer have commands, or your enable secret, sent
  where you do not see them. A platform definition the workspace adds or
  changes drives a job or a backup on login only once you have read and
  approved it on this computer; the approval is kept in the app's data
  folder against a digest of the whole definition, so any change to it asks
  again. A job's pre-flight names each host's definition and whether it is
  the workspace's, shows an unapproved one with every command and pattern,
  and the job does not start until it is approved. The first backup on login
  of a host asks, naming the lines it would send, and the header says
  **Backing up** while it runs. A file job that puts the file in a
  definition's file folder needs the same approval. A command or file folder
  holding a character that shows as nothing or turns the text around is
  refused. After updating, you are asked once per host with backup on login
  (again if its address, port or profile changes) and once per definition of
  the workspace that a job uses [89].
