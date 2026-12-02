New

- A failed or cancelled SFTP transfer in the Files tab keeps its partial file and can be resumed: Resume compares what is already there with the device's side (the size and the last 256 KiB), asks, and sends only the rest. SCP cannot resume, and says so [164].

Fixed

- A transfer on a slow link is no longer failed as stalled while the device keeps answering: the stall rule fires only when no byte arrives for three connect timeouts [164].
