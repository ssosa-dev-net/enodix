// The release server of the update-path check (#88), run by
// scripts/sandbox-installer.ps1 inside Windows Sandbox with the mapped Node:
// https on localhost with the certificate the sandbox made and trusts, and
// the files of scripts/update-path-build.mjs.
//
//   node update-path-server.mjs <folder> <port> <pfx> <pfx password> <log>
//
// `/latest.json` is the folder's `latest.json`, which the check swaps
// between the good and the forged manifest; `/old/...` and `/new/...` are
// the installers and their signatures. Every request is written to <log>.

import {
  appendFileSync,
  createReadStream,
  existsSync,
  readFileSync,
} from "node:fs";
import { createServer } from "node:https";
import { join, normalize, sep } from "node:path";

const [folder, port, pfx, passphrase, log] = process.argv.slice(2);
if (!log) {
  console.error(
    "usage: update-path-server.mjs <folder> <port> <pfx> <password> <log>",
  );
  process.exit(2);
}

const server = createServer(
  { pfx: readFileSync(pfx), passphrase },
  (request, response) => {
    const path = decodeURIComponent(
      new URL(request.url, "https://localhost").pathname,
    );
    const file = normalize(join(folder, path));
    const found = file.startsWith(folder + sep) && existsSync(file);
    appendFileSync(
      log,
      `${new Date().toISOString()} ${request.method} ${path} ${found ? 200 : 404}\n`,
    );
    if (!found) {
      response.writeHead(404).end();
      return;
    }
    response.writeHead(200, {
      "content-type": path.endsWith(".json")
        ? "application/json"
        : "application/octet-stream",
    });
    createReadStream(file).pipe(response);
  },
);
server.listen(Number(port), () => appendFileSync(log, "listening\n"));
