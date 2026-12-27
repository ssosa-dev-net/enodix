// Where the host list writes an environment's word (#705): on the topmost
// folder that is all of one environment, on a host outside such a folder,
// and on the rows whose folder may be out of sight.

import { expect, test } from "vitest";
import { folderEnvironments, rowEnvironment } from "./environments";
import { treeRows, type TreeRow } from "./treeRows";
import { parentPath, type Environment, type Folder } from "./workspace";

const folder = (path: string, hosts: string[], folders: Folder[] = []) =>
  ({
    name: path.split("/").at(-1),
    path,
    folders,
    hosts: hosts.map((name) => ({
      id: path ? `${path}/${name}.yaml` : `${name}.yaml`,
      name,
    })),
  }) as unknown as Folder;

const tree = folder(
  "",
  ["alone"],
  [
    folder(
      "Europe",
      ["bastion"],
      [
        folder(
          "Europe/Spain",
          [],
          [
            folder("Europe/Spain/Madrid", ["mad-1", "mad-2"]),
            folder("Europe/Spain/Vigo", ["vgo-1"]),
          ],
        ),
      ],
    ),
    folder("Empty", []),
    folder("Lab", ["lab-1"]),
  ],
);

const environmentOf = (id: string): Environment | null =>
  id.startsWith("Europe/Spain")
    ? "production"
    : id.startsWith("Lab")
      ? "lab"
      : id === "alone.yaml"
        ? "staging"
        : null;

function said(open: string[], always: string[] = []) {
  const folders = folderEnvironments(tree, environmentOf);
  const rows = treeRows(
    tree,
    Object.fromEntries(open.map((path) => [path, true])),
    () => true,
    () => true,
  );
  return rows.map((row: TreeRow) => {
    const path = row.kind === "folder" ? row.folder.path : row.host.id;
    const parent = row.kind === "folder" ? parentPath(path) : row.parent;
    const says = rowEnvironment(
      row,
      parent,
      folders,
      environmentOf,
      always.includes(path),
    );
    const word = says.word ? "word" : says.someProduction ? "some" : "";
    return [path, says.line ?? "", word].join(" ").trim();
  });
}

test("the word stands where the line starts, and a mixed folder only says it holds some production", () => {
  expect(said(["Europe", "Europe/Spain", "Europe/Spain/Madrid"])).toEqual([
    "Europe",
    "Europe/Spain production word",
    "Europe/Spain/Madrid production",
    "Europe/Spain/Madrid/mad-1.yaml production",
    "Europe/Spain/Madrid/mad-2.yaml production",
    "Europe/Spain/Vigo production",
    "Europe/bastion.yaml",
    "Empty",
    "Lab lab word",
    "alone.yaml staging word",
  ]);
  expect(said([])[0]).toBe("Europe  some");
});

test("a row whose folder may be out of sight has the word too", () => {
  expect(
    said(
      ["Europe", "Europe/Spain", "Europe/Spain/Madrid"],
      ["Europe/Spain/Madrid/mad-2.yaml", "Europe/bastion.yaml"],
    ).filter((row) => row.includes("mad-2") || row.includes("bastion")),
  ).toEqual([
    "Europe/Spain/Madrid/mad-2.yaml production word",
    "Europe/bastion.yaml",
  ]);
});
