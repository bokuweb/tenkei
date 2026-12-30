#!/bin/sh
# Link a local Tenkei checkout or unpacked crate without installing Node.
set -eu
case "${1-}" in
  .agents|.claude) [ "$#" -eq 1 ] || exit 2 ;;
  *) echo "Choose .agents or .claude from the project root" >&2; exit 2 ;;
esac
source_dir=$(CDPATH= cd -P "$(dirname "$0")/../.." && pwd -P)
folder=$1/skills
for parent in "$1" "$folder"; do
  if [ -L "$parent" ]; then
    echo "Refusing to write through $parent" >&2
    exit 1
  fi
done
# Check all destinations before creating any links.
set -- "$source_dir/tenkei" "$source_dir"/tenkei-*
for skill do
  test -f "$skill/SKILL.md" || { echo "Missing SKILL.md in $skill" >&2; exit 1; }
  link="$folder/${skill##*/}"
  if [ -L "$link" ] && [ "$link" -ef "$skill" ]; then continue; fi
  if [ -e "$link" ] || [ -L "$link" ]; then
    echo "Preserving existing skill at $link" >&2
    exit 1
  fi
done
mkdir -p "$folder"
for skill do
  link="$folder/${skill##*/}"
  if [ ! -L "$link" ]; then
    ln -s "$skill" "$link"
    echo "$link -> $skill"
  fi
done
