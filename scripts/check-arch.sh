#!/bin/sh
# Architecture constraint: rmcp (and its re-exports) may only be used inside crate fmcp.
# Design constraint: "test larangan rmcp:: di luar fmcp-mcp".
set -e
violations=0
for f in $(git ls-files 'crates/*/src/*.rs'); do
  crate=$(echo "$f" | cut -d/ -f2)
  case "$crate" in
    fmcp) ;;
    *) grep -nE 'use rmcp|rmcp::' "$f" && violations=1 && echo "VIOLATION: rmcp used outside fmcp in $f" ;;
  esac
done
exit $violations
