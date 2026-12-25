<script lang="ts">
  // The SFTP panel (#137): the temporary SFTP server's form, state and log
  // (`LoginServerPanel`, shared with the FTP panel), with the host keys
  // made for each start.
  import LoginServerPanel from "./LoginServerPanel.svelte";
  import { outcomeText } from "./serve";
  import {
    followSftp,
    refreshSftp,
    sftp,
    sftpExample,
    sftpOffer,
    startSftp,
    stopSftp,
  } from "./sftp.svelte";

  let { onclose }: { onclose: () => void } = $props();
</script>

<LoginServerPanel
  marker="sftp"
  name="SFTP"
  lead="Serves one folder to devices that copy files over SFTP (an image, a config), until you stop it or its time is up. Each start makes a new user name, password and host keys, shown here once it listens. Only file transfer is served: no shell, no command, no forwarding. It opens a port on the network. The firewall of this computer may ask whether to let the app use it, or must be told to."
  last={sftp.status}
  follow={followSftp}
  refresh={refreshSftp}
  askOffer={sftpOffer}
  onstart={startSftp}
  onstop={stopSftp}
  rows={(running) =>
    running.hostKeys.map((key) => ({
      label: key.algorithm,
      value: key.fingerprint,
      mark: { "data-sftp-host-key": key.algorithm },
    }))}
  note="Made for this start, never stored: the device logs in with this user name and password, and should show one of these host keys."
  example={(running) => sftpExample(running)}
  outcome={(entry) => outcomeText(entry.outcome)}
  {onclose}
/>
