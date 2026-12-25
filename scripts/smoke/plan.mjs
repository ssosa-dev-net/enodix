// Which areas of the smoke test (areas.mjs) a run takes, in the table's order.

/**
 * The areas to run: all of them; those of `group`; or those `only` names
 * (separated by commas). An area brings the areas it needs with it. Throws
 * with the names there are when one is not among them.
 */
export function planned(areas, { only = null, group = null } = {}) {
  const byName = new Map(areas.map((area) => [area.name, area]));
  if (only && group) throw new Error("name areas or a group, not both");
  let chosen = areas;
  if (group) {
    const groups = groupsOf(areas);
    if (!groups.includes(group)) {
      throw new Error(`no group ${group}: there are ${groups.join(", ")}`);
    }
    chosen = areas.filter((area) => area.group === group);
  } else if (only) {
    chosen = only.split(",").map((name) => {
      const area = byName.get(name.trim());
      if (!area) {
        throw new Error(
          `no area ${name.trim()}: there are ${[...byName.keys()].join(", ")}`,
        );
      }
      return area;
    });
  }
  const taken = new Set();
  const take = (area) => {
    if (taken.has(area)) return;
    taken.add(area);
    for (const name of area.needs ?? []) take(byName.get(name));
  };
  chosen.forEach(take);
  return areas.filter((area) => taken.has(area));
}

/** The groups CI runs side by side, in the order of the table. */
export function groupsOf(areas) {
  return [...new Set(areas.map((area) => area.group))];
}
