// Shows the theme the window showed last before anything is drawn, so that
// no window flashes in another one while the preferences are read. What it
// reads was kept by `showTheme` (src/lib/preferences.svelte.ts).
(function () {
  var root = document.documentElement;
  var dark = matchMedia("(prefers-color-scheme: dark)").matches;
  try {
    var last = (localStorage.getItem("theme") || "").split(" ");
    if (last[0] === "dark" || last[0] === "light") dark = last[0] === "dark";
    var palette = dark ? last[1] : last[2];
    if (palette) root.dataset.palette = palette;
  } catch (error) {
    // Nothing kept: the system's, in the default theme.
  }
  root.dataset.theme = dark ? "dark" : "light";
})();
