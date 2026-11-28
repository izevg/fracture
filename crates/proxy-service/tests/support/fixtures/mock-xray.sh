#!/bin/sh
if [ "$1" = "version" ]; then echo "Xray 25.1.1 (Mock)"; exit 0; fi
if [ "$1" = "run" ] && [ "$2" = "-test" ]; then exit 0; fi
if [ "$1" = "run" ]; then sleep 60; fi
