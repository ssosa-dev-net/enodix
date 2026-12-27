import { expect, test } from "vitest";
import type { CommandTable } from "./jobs";
import { cellText, columnText, shownRows } from "./tableRows";

const row = (
  name: string,
  ...cells: CommandTable["rows"][number]["cells"]
) => ({
  host: `${name}.yaml`,
  name,
  cells,
});
const rows = [
  row("sw2", "Gi1/0/10", "up"),
  row("sw1", "Gi1/0/2", ""),
  row("sw10", "Gi1/0/1", "down"),
];
const names = (shown: typeof rows) => shown.map(({ name }) => name);

test("a cell with several values is one line, as in the CSV file", () => {
  expect(cellText("up")).toBe("up");
  expect(cellText(["10", "20"])).toBe("10, 20");
  expect(
    cellText([
      { port: "Gi1", state: "up" },
      { port: "Gi2", state: null },
    ]),
  ).toBe("port=Gi1 state=up, port=Gi2");
  expect(columnText("ip_address")).toBe("IP address");
  expect(columnText("vlan_id")).toBe("VLAN ID");
  expect(columnText("config_register")).toBe("Config register");
});

test("ports and names sort by their numbers, empty cells last either way", () => {
  expect(names(shownRows(rows, "", null))).toEqual(["sw2", "sw1", "sw10"]);
  const by = (column: number, down: boolean) =>
    names(shownRows(rows, "", { column, down }));
  expect(by(-1, false)).toEqual(["sw1", "sw2", "sw10"]);
  expect(by(0, false)).toEqual(["sw10", "sw1", "sw2"]);
  expect(by(0, true)).toEqual(["sw2", "sw1", "sw10"]);
  expect(by(1, false)).toEqual(["sw10", "sw2", "sw1"]);
  expect(by(1, true)).toEqual(["sw2", "sw10", "sw1"]);
});

test("every word of the filter must be in the row", () => {
  expect(names(shownRows(rows, " UP  sw2 ", null))).toEqual(["sw2"]);
  expect(names(shownRows(rows, "sw1", null))).toEqual(["sw1", "sw10"]);
  expect(shownRows(rows, "up down", null)).toEqual([]);
});
