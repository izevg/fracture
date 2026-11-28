#!/bin/sh
# Passes validation, then deletes itself when "$0.armed" exists, so the next
# spawn fails (NotFound). Lets a test fail a restart after a successful validate.
if [ "$1" = "version" ]; then echo "Xray 25.1.1 (Mock)"; exit 0; fi
if [ "$1" = "run" ] && [ "$2" = "-test" ]; then
  if [ -f "$0.armed" ]; then rm -f "$0"; fi
  exit 0
fi
if [ "$1" = "run" ]; then sleep 60; fi
