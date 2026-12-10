# FMCP developer targets (plan 04, task 5).
# Rust goes through `mise exec` per README; UI via npm in ui/.
# `build` embeds the UI; plain `cargo build` stays UI-free.

MISE := mise exec --
CARGO := $(MISE) cargo
UI := cd ui && npm ci && npm run build

.PHONY: help build build-ui ui test test-ui lint fmt run docker docker-build release

help:
	@grep -E '^[a-z-]+:' Makefile | cut -d: -f1 | sed 's/^/  make /'

# Full release binary with embedded UI (build-ui first so rust-embed
# picks up a fresh dist). Debug profile; add --release manually if needed.
build: build-ui
	$(CARGO) build -p fmcp --features embed-ui

build-ui:
	$(UI)

# Alias named in SPEC.md (`make ui`).
ui: build-ui

test:
	$(CARGO) test --workspace

# Embed tests need ui/dist built + the feature; without it the test
# file compiles to zero tests (see crates/fmcp-server/tests/embed_ui.rs).
test-ui: build-ui
	$(CARGO) test -p fmcp-server --features embed-ui --test embed_ui

lint:
	$(CARGO) clippy --workspace --all-targets -- -D warnings

fmt:
	$(CARGO) fmt --all -- --check

run:
	$(CARGO) run -p fmcp -- serve

# Docker image (plan 04, task 6): multi-stage build, embedded UI.
# First run creates the DB + secret in the /data volume and serves
# /health within seconds; override the tag with IMAGE=... .
IMAGE ?= fmcp
docker: docker-build

docker-build:
	docker build -t $(IMAGE) .

# Release prep lands in T29 (release pipeline); print the gate instead
# of inventing a release flow here.
release:
	@echo "release: see docs release pipeline (T29); gate = check:full + tag"
	$(MISE) npm run check:full
