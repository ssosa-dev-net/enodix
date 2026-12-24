Fixed

- A workspace file with a very large number of custom fields, tags or web links no
  longer holds up the opening: 100,000 custom fields in one host took half a
  minute [502].

Changed

- A workspace file larger than 4 MB is not read. It is named in the list of
  problems and the rest of the workspace opens; before, the app read it whole,
  however large it was [502].
