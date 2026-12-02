New

- Session logs start a new file at midnight and at a size (100 MiB unless set), named with `_part002`, `_part003` after the usual name so they sort. New settings `log_rotate_daily` and `log_max_size`, inherited like the other log settings [152].
- **Keep logs (days)** (`log_keep_days`), off unless set, deletes old log files when a log starts, only ones the log file naming can have made, in the host's log folder [152].
- **Raw log** (`log_raw`) also writes the bytes the device sent, exactly as received, to a `.raw` file beside the text log; it rotates and is cleaned up the same way [152].
