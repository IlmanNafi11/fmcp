#!/bin/sh
# Architecture constraint: the pinned rmcp SDK (and its re-exports) may only be
# used inside crate fmcp-mcp. Design constraint: "test larangan rmcp:: di luar
# fmcp-mcp". Scans every crate except fmcp-mcp (src, tests, benches, examples).
set -e
violations=0
for f in $(git ls-files 'crates/*/src/*.rs' 'crates/*/tests/*.rs' 'crates/*/benches/*.rs' 'crates/*/examples/*.rs'); do
  crate=$(echo "$f" | cut -d/ -f2)
  case "$crate" in
    fmcp-mcp) continue ;;
    *) if grep -nE 'use rmcp|rmcp::' "$f"; then
         violations=1
         echo "VIOLATION: rmcp used outside fmcp-mcp in $f"
       fi ;;
  esac
done
exit $violations
