#!/usr/bin/env bash
# Puts clang on the PATH of a Windows on ARM runner, for the steps after this
# one (GitHub Actions' $GITHUB_PATH): ring builds its code for
# aarch64-pc-windows-msvc with clang only (its BUILDING.md), and the cc crate
# finds it there. GitHub's windows-11-arm image has LLVM installed; this
# fails, saying why, if neither the PATH nor LLVM's folder has it (#172).
set -euo pipefail

if command -v clang >/dev/null 2>&1; then
  clang --version
  exit 0
fi
llvm="${ProgramFiles:-C:\\Program Files}\\LLVM\\bin"
if [ -x "$(cygpath -u "$llvm")/clang.exe" ]; then
  "$(cygpath -u "$llvm")/clang.exe" --version
  echo "$llvm" >> "$GITHUB_PATH"
  exit 0
fi
echo "no clang on the PATH or in $llvm: ring needs it to build for Windows on ARM"
exit 1
