#!/bin/sh
# Architecture constraint: the pinned rmcp SDK (and its re-exports) may only be
# used inside crate fmcp-mcp. Design constraint: "test larangan rmcp:: di luar
# fmcp-mcp". Production surface only: every crate's `src/` except `fmcp-mcp`,
# plus any test/bench/example file that *uses* the SDK through a path the
# grep can see. The guard test (`no_rmcp_outside_mcp_crate.rs`) itself
# contains the needle strings by construction, so test files are scanned
# with that one file excluded; scanning production `src/` is the real gate.
set -e
violations=0
for f in $(git ls-files 'crates/*/src/*.rs' 'crates/*/tests/*.rs' 'crates/*/benches/*.rs' 'crates/*/examples/*.rs' | grep -v 'no_rmcp_outside_mcp_crate.rs'); do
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
