Fixed

- A schedule that is held because devices refused a credential profile's
  password, or did not answer, stays held when only a jump host accepts that
  password in a later run. It sent the wrong password to the devices
  again [658].
