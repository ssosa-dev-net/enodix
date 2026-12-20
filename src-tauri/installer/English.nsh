; The installer's English text (bundle > windows > nsis > customLanguageFiles).
; It replaces Tauri's own English.nsh, so it must have every string of the
; Tauri version this repository pins: the lines up to deleteAppData are
; Tauri 2.12's file, deleteAppData says what the box really deletes, and the
; strings after it are enodix's own (src-tauri/installer/hooks.nsh). On a
; Tauri update, compare with the English.nsh it writes beside installer.nsi
; (target/release/nsis/x64/).
LangString addOrReinstall ${LANG_ENGLISH} "Add/Reinstall components"
LangString alreadyInstalled ${LANG_ENGLISH} "Already Installed"
LangString alreadyInstalledLong ${LANG_ENGLISH} "${PRODUCTNAME} ${VERSION} is already installed. Select the operation you want to perform and click Next to continue."
LangString appRunning ${LANG_ENGLISH} "{{product_name}} is running! Please close it first then try again."
LangString appRunningOkKill ${LANG_ENGLISH} "{{product_name}} is running!$\nClick OK to kill it"
LangString chooseMaintenanceOption ${LANG_ENGLISH} "Choose the maintenance option to perform."
LangString chooseHowToInstall ${LANG_ENGLISH} "Choose how you want to install ${PRODUCTNAME}."
LangString createDesktop ${LANG_ENGLISH} "Create desktop shortcut"
LangString dontUninstall ${LANG_ENGLISH} "Do not uninstall"
LangString dontUninstallDowngrade ${LANG_ENGLISH} "Do not uninstall (Downgrading without uninstall is disabled for this installer)"
LangString failedToKillApp ${LANG_ENGLISH} "Failed to kill {{product_name}}. Please close it first then try again"
LangString installingWebview2 ${LANG_ENGLISH} "Installing WebView2..."
LangString newerVersionInstalled ${LANG_ENGLISH} "A newer version of ${PRODUCTNAME} is already installed! It is not recommended that you install an older version. If you really want to install this older version, it's better to uninstall the current version first. Select the operation you want to perform and click Next to continue."
LangString older ${LANG_ENGLISH} "older"
LangString olderOrUnknownVersionInstalled ${LANG_ENGLISH} "An $R4 version of ${PRODUCTNAME} is installed on your system. It's recommended that you uninstall the current version before installing. Select the operation you want to perform and click Next to continue."
LangString silentDowngrades ${LANG_ENGLISH} "Downgrades are disabled for this installer, can't proceed with the silent installer, please use the graphical interface installer instead.$\n"
LangString unableToUninstall ${LANG_ENGLISH} "Unable to uninstall!"
LangString uninstallApp ${LANG_ENGLISH} "Uninstall ${PRODUCTNAME}"
LangString uninstallBeforeInstalling ${LANG_ENGLISH} "Uninstall before installing"
LangString unknown ${LANG_ENGLISH} "unknown"
LangString webview2AbortError ${LANG_ENGLISH} "Failed to install WebView2! The app can't run without it. Try restarting the installer."
LangString webview2DownloadError ${LANG_ENGLISH} "Error: Downloading WebView2 Failed - $0"
LangString webview2DownloadSuccess ${LANG_ENGLISH} "WebView2 bootstrapper downloaded successfully"
LangString webview2Downloading ${LANG_ENGLISH} "Downloading WebView2 bootstrapper..."
LangString webview2InstallError ${LANG_ENGLISH} "Error: Installing WebView2 failed with exit code $1"
LangString webview2InstallSuccess ${LANG_ENGLISH} "WebView2 installed successfully"
LangString deleteAppData ${LANG_ENGLISH} "Also delete settings, saved logins and the vault, config backups, kept job results, session logs and the Python environment"
LangString enodixClearKeychain ${LANG_ENGLISH} "Removing the saved logins from Windows Credential Manager..."
LangString enodixKeychainNotCleared ${LANG_ENGLISH} "The saved logins could not be removed from Windows Credential Manager. Remove the entries whose names start with ${BUNDLEID} or ${ENODIX_FORMER_IDENTIFIERS} there."
LangString enodixRemoveSchedules ${LANG_ENGLISH} "Removing the scheduled tasks ${PRODUCTNAME} registered..."
LangString enodixSchedulesNotRemoved ${LANG_ENGLISH} "Some scheduled tasks ${PRODUCTNAME} registered could not be removed. Remove them in Task Scheduler, in the ${PRODUCTNAME} folder."
LangString enodixSchedulesKept ${LANG_ENGLISH} "Keeping the scheduled tasks ${PRODUCTNAME} registered: the version being installed runs them."
