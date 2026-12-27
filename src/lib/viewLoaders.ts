// The view tabs, loaded when first opened (#81): each is its own chunk, so
// a window carries only what it shows. Module-level functions so that
// `Lazy.svelte` loads each once.
export const loadPreferences = () => import("./PreferencesView.svelte");
export const loadJobTab = () => import("./JobTab.svelte");
export const loadRunView = () => import("./RunView.svelte");
export const loadConfigHistory = () => import("./ConfigHistory.svelte");
export const loadFilesTab = () => import("./FilesTab.svelte");
export const loadForwardsTab = () => import("./ForwardsTab.svelte");
export const loadNetworkTools = () => import("./NetworkTools.svelte");
export const loadCsvImport = () => import("./CsvImport.svelte");
export const loadNornirImport = () => import("./NornirImport.svelte");
export const loadSshConfigImport = () => import("./SshConfigImport.svelte");
export const loadSessionImport = () => import("./SessionImport.svelte");
export const loadPlatforms = () => import("./Platforms.svelte");
export const loadEnrichReview = () => import("./EnrichReview.svelte");
export const loadNeighbours = () => import("./NeighboursView.svelte");
export const loadChecks = () => import("./ChecksView.svelte");
export const loadPythonSetup = () => import("./PythonSetup.svelte");
