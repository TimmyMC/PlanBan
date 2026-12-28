#!/usr/bin/env bash
# Builds the box and starts it. The program and its sample project come as a tar on stdin, which
# is only unpacked inside. The box has no network, no mounts and no variables of this machine.
#
#   start.sh NAME < trial.tar
set -euo pipefail
export MSYS_NO_PATHCONV=1 # for Git Bash
here=$(cd "$(dirname "$0")" && (pwd -W 2>/dev/null || pwd))

docker build -q -t ux-trial "$here" > /dev/null
docker run -d --rm --init --name "$1" --network none --cap-drop ALL \
  --security-opt no-new-privileges --memory 2g --pids-limit 400 ux-trial > /dev/null
docker exec -i "$1" tar -x --no-same-owner -C /trial
docker exec "$1" chmod +x /trial/clabby # a tar made on Windows says it is not
docker exec "$1" sh /trial/.github/ux-trial/sample/setup.sh
docker exec "$1" rex server start > /dev/null
