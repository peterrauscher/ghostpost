#!/usr/bin/env bash
set -euo pipefail

# Keep the real checkout and every user's Git config out of the fixture.
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
while read -r name; do unset "$name"; done < <(git -C "$root" rev-parse --local-env-vars)
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL="$tmp/global"
git init -q "$tmp/repo"
cd "$tmp/repo"
mkdir scripts
cp "$root/scripts/install-git-hooks.sh" scripts/

./scripts/install-git-hooks.sh
[[ $(git config --local --get core.hooksPath) == .githooks ]]
./scripts/install-git-hooks.sh
[[ $(git config --local --get-all core.hooksPath) == .githooks ]]
[[ ! -e $GIT_CONFIG_GLOBAL ]]

git config --local core.hooksPath "$(pwd -P)/.githooks"
./scripts/install-git-hooks.sh
[[ $(git config --local --get core.hooksPath) == "$(pwd -P)/.githooks" ]]

expect_refusal() {
  local status=0 current
  ./scripts/install-git-hooks.sh || status=$?
  [[ $status == 1 ]]
  current=$(git config --get core.hooksPath)
  [[ $current == "$1" ]]
}

for path in .husky '' /dev/null; do
  git config --local core.hooksPath "$path"
  expect_refusal "$path"
done

git config --local --unset core.hooksPath
git config --global core.hooksPath /managed/hooks
expect_refusal /managed/hooks
if git config --local --get core.hooksPath; then
  echo 'Installer shadowed an inherited hook manager' >&2
  exit 1
fi
echo 'Hook installation, repeat runs and manager conflicts passed'
