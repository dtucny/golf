#!/usr/bin/env bash
# Checks that every example is well-formed XML in the GOLF namespace, and that
# the example embedded in the spec is identical to examples/workshop-vlog.gol.
set -euo pipefail
cd "$(dirname "$0")/.."

status=0
for f in examples/*.gol; do
  if xmllint --noout "$f"; then
    if grep -q 'xmlns="urn:x-golf:0.1"' "$f"; then
      echo "ok       $f"
    else
      echo "FAIL     $f: root is not in the urn:x-golf:0.1 namespace"; status=1
    fi
  else
    echo "FAIL     $f: not well-formed"; status=1
  fi
done

spec=spec/golf-0.1.md
if diff <(awk '/^```xml$/{on=1;next} /^```$/{on=0} on' "$spec") examples/workshop-vlog.gol >/dev/null; then
  echo "ok       example in $spec matches examples/workshop-vlog.gol"
else
  echo "FAIL     example in $spec differs from examples/workshop-vlog.gol"; status=1
fi
exit $status
