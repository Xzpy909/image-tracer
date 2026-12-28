#!/bin/sh
# Downloads the BMP Suite test images into tests/bmp/suite, from the copy that
# the Pillow project keeps.
set -eu
commit=bdb90fd209a0e2cbbb82f55c7d2edcd22a68ccdc
cd "$(dirname "$0")"
rm -rf suite
mkdir -p suite/g suite/q suite/b
trap 'rm -rf suite' EXIT
while read -r name _; do
    curl -fsSL -o "suite/$name" \
        "https://raw.githubusercontent.com/python-pillow/Pillow/$commit/Tests/images/bmp/$name"
done < suite.txt
trap - EXIT
