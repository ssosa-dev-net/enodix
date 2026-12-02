New

- A credential profile that logs in with the SSH agent can name its key, picked from the agent's list in the Credentials view by comment and fingerprint. That key is tried first (its certificates before it), or alone with "Only this key", so an agent holding many keys no longer uses up a device's few allowed tries. A failed agent login says how many keys were tried [122].
