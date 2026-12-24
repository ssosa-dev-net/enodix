Fixed

- A value written without quotes in a workspace file is used as it is
  written. A custom field `asn: 65000.10` was sent to the device as `65000.1`,
  another autonomous system, and versions, phone numbers and values such as
  `0x1A2B` or `True` could change the same way. Saving a host no longer
  rewrites such values either. A value an earlier version has already saved
  shortened stays short: check those fields [515].
