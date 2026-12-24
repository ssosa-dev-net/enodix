Fixed

- Deleting a folder asks first whenever there are files in it, and says what
  they are ("12 files, 8 of them hosts that could not be read"). Before, a
  folder that showed no hosts was deleted at once, even when its host files
  had a merge conflict in them or it held your scripts [516].

Changed

- Deleted hosts and folders go to the system's recycle bin where there is one
  (the trash on Linux) [516].
