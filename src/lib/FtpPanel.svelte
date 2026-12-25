<script lang="ts">
  // The FTP panel (#137): the temporary FTP server's form, state and log
  // (`LoginServerPanel`, shared with the SFTP panel), with the ports of its
  // passive transfers, and that FTP is not encrypted.
  import LoginServerPanel from "./LoginServerPanel.svelte";
  import {
    followFtp,
    ftp,
    ftpExample,
    ftpOffer,
    ftpOutcomeText,
    refreshFtp,
    startFtp,
    stopFtp,
  } from "./ftp.svelte";

  let { onclose }: { onclose: () => void } = $props();
</script>

<LoginServerPanel
  marker="ftp"
  name="FTP"
  lead="Serves one folder to old devices that copy files only over FTP (an image, a config), until you stop it or its time is up. Each start makes a new user name and password, shown here once it listens; there is no anonymous login. It opens a port on the network, and one more for each passive transfer. The firewall of this computer may ask whether to let the app use it, or must be told to."
  warning="FTP is not encrypted: anyone on the network path can read the user name, the password and the files. If the device can copy over SFTP, use the SFTP server."
  last={ftp.status}
  follow={followFtp}
  refresh={refreshFtp}
  askOffer={ftpOffer}
  onstart={startFtp}
  onstop={stopFtp}
  rows={(running) => [
    {
      label: "Passive ports",
      value: `${running.passivePorts.first}-${running.passivePorts.last}`,
      mark: { "data-ftp-passive-ports": "" },
    },
  ]}
  note="Made for this start, never stored: the device logs in with this user name and password. Set it to binary mode for an image. A firewall must let the device reach the port it listens on and the passive ports."
  example={(running) => ftpExample(running)}
  counts={(running) =>
    running.strangers > 0
      ? `; ${running.strangers} data connections from other addresses, closed`
      : ""}
  outcome={ftpOutcomeText}
  {onclose}
/>
