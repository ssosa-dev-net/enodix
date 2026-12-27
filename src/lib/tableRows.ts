// The rows of a run's table as it shows them (#712): each cell as one text,
// filtered and sorted.

import type { CommandTable, TableCell } from "./jobs";

type Row = CommandTable["rows"][number];

/** A column to sort by (-1: the host), upwards or down. */
export interface Sort {
  column: number;
  down: boolean;
}

/** `cell` in one line, as the CSV file has it. */
export function cellText(cell: TableCell): string {
  if (typeof cell === "string") return cell;
  return cell
    .map((item) =>
      typeof item === "string"
        ? item
        : Object.entries(item)
            .filter(([, text]) => text)
            .map(([name, text]) => `${name}=${text}`)
            .join(" "),
    )
    .join(", ");
}

/** Written in capitals in a column's name. */
const SHORT = /\b(acl|as|bgp|id|ip|ipv4|ipv6|mac|mtu|vlan|vrf)\b/g;

/** A column's name for people: `ip_address` as "IP address". */
export function columnText(name: string): string {
  const words = name
    .replaceAll("_", " ")
    .replaceAll(SHORT, (word) => word.toUpperCase().replace(/^IPV/, "IPv"));
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** Numbers by what they count, so Gi1/0/2 comes before Gi1/0/10. */
const order = new Intl.Collator("en", { numeric: true, sensitivity: "base" });

/** The rows that hold every word of `filter`, sorted. Empty cells come last
 * either way. */
export function shownRows(
  rows: Row[],
  filter: string,
  sort: Sort | null,
): Row[] {
  const words = filter.toLowerCase().split(/\s+/).filter(Boolean);
  const kept =
    words.length === 0
      ? rows
      : rows.filter((row) => {
          const text = [row.name, ...row.cells.map(cellText)]
            .join("\n")
            .toLowerCase();
          return words.every((word) => text.includes(word));
        });
  if (sort === null) return kept;
  const { column, down } = sort;
  const text = (row: Row) =>
    column < 0 ? row.name : cellText(row.cells[column]);
  return kept
    .map((row) => ({ row, key: text(row) }))
    .sort((a, b) => {
      if (a.key === "" || b.key === "")
        return Number(a.key === "") - Number(b.key === "");
      return down ? order.compare(b.key, a.key) : order.compare(a.key, b.key);
    })
    .map(({ row }) => row);
}
