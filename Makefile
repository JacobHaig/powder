# ============================================================================
# Powder - developer command reference
# ----------------------------------------------------------------------------
# Run `make` (or `make help`) to list every target.
#
#   JOBS   parallel cargo jobs per project, default 2.
#          HARD LIMIT: keep the whole PC at <= 6 cargo jobs — other agents
#          build concurrently; cargo file-locks will briefly serialize.
#          Do not raise past 2.
#
# Benchmarks are timing-sensitive: give the PC a quiet window (close other
# builds and heavy apps) or the numbers skew high.
#
# Startup state hooks read by the game binary:
#   POWDER_SMOKE_LEVEL=<n>      boot straight into campaign level <n> (0-based)
#   POWDER_SMOKE_LEVELSELECT=1  boot into the level-select screen
#   POWDER_SMOKE_SANDBOX=1      boot into sandbox mode
# ============================================================================

JOBS    ?= 2
CARGO   := cargo
PROFILE := --release

.PHONY: help build debug check fmt clippy test test-lib test-bin \
        run sandbox level-select level capture \
        bench-busy bench-empty bench-baseline-busy bench-baseline-empty \
        levels-check levels-generate levels-validate levels-playtest \
        levels-show levels-all pyre-spec \
        clean

help:
	@echo "Powder - make targets"
	@echo ""
	@echo "  Build"
	@echo "    make build              release build"
	@echo "    make debug              debug build"
	@echo "    make check              fast compile check (cargo check)"
	@echo "    make fmt                rustfmt the source"
	@echo "    make clippy             run clippy lints"
	@echo ""
	@echo "  Test"
	@echo "    make test               all tests (lib + bin), release"
	@echo "    make test-lib           library tests only"
	@echo "    make test-bin           binary tests only"
	@echo ""
	@echo "  Play  (opens the game window)"
	@echo "    make run                launch - boots to the menu"
	@echo "    make sandbox            launch straight into sandbox mode"
	@echo "    make level-select       launch into the level-select screen"
	@echo "    make level LEVEL=1      launch into campaign level <LEVEL> (0-based)"
	@echo ""
	@echo "  Capture  (headless - NO window ever opens)"
	@echo "    make capture CAPTURE_ARGS=\"--level 0 --ticks 100 --out shot.bmp\""
	@echo "    make capture-list       list campaign levels (capture indices)"
	@echo "    src/bin/powder-capture.rs renders a world/HUD state to a BMP"
	@echo "    with no SDL window; pass --help to the binary for all flags."
	@echo ""
	@echo "  Benchmarks  (quiet PC recommended)"
	@echo "    make bench-busy             busy-world tick benchmark"
	@echo "    make bench-empty            empty-world tick benchmark"
	@echo "    make bench-baseline-busy    baseline busy (dirty-chunk skip off)"
	@echo "    make bench-baseline-empty   baseline empty (dirty-chunk skip off)"
	@echo ""
	@echo "  Level tools  (tools/levelgen - docs: tools/levelgen/README.md)"
	@echo "    make levels-check           fast loop: generator drift + validate + playtest"
	@echo "    make levels-generate        regenerate levels/*.json (deterministic)"
	@echo "    make levels-validate        validate level JSONs against the schema"
	@echo "    make levels-playtest        headless playtest of every level"
	@echo "    make levels-show            summarize levels (ARGS=--ascii for terrain maps)"
	@echo "    make levels-all             regenerate + validate + playtest"
	@echo "    make pyre-spec              run the L3 spec-lattice baseline experiment"
	@echo ""
	@echo "    tip: pass tool flags with ARGS (quote multi-word values), e.g."
	@echo "         make levels-playtest ARGS=\"--level 2\""
	@echo "         make levels-show     ARGS=--ascii"
	@echo ""
	@echo "  Clean"
	@echo "    make clean                cargo clean (root + levelgen)"
	@echo ""
	@echo "  Examples"
	@echo "    make levels-check           verify levels end-to-end (the fast loop)"
	@echo "    make level LEVEL=2        play campaign level 2 (The Dam)"
	@echo ""

build:
	$(CARGO) build $(PROFILE) -j $(JOBS)

debug:
	$(CARGO) build -j $(JOBS)

check:
	$(CARGO) check $(PROFILE) -j $(JOBS)

fmt:
	$(CARGO) fmt

clippy:
	$(CARGO) clippy $(PROFILE) -j $(JOBS)

test:
	$(CARGO) test $(PROFILE) -j $(JOBS)

test-lib:
	$(CARGO) test $(PROFILE) --lib -j $(JOBS)

test-bin:
	$(CARGO) test $(PROFILE) --bin powder -j $(JOBS)

run:
	$(CARGO) run $(PROFILE)

sandbox:
	POWDER_SMOKE_SANDBOX=1 $(CARGO) run $(PROFILE)

level-select:
	POWDER_SMOKE_LEVELSELECT=1 $(CARGO) run $(PROFILE)

level:
	@test -n "$(LEVEL)" || { echo "usage: make level LEVEL=<n>   (0-based level index)"; exit 2; }
	POWDER_SMOKE_LEVEL=$(LEVEL) $(CARGO) run $(PROFILE)

# Headless capture: powder-capture drives the lib's sim API and rasterises to
# a BMP itself - it never initialises SDL video, so no window can appear.
capture:
	@test -n "$(CAPTURE_ARGS)" || { echo "usage: make capture CAPTURE_ARGS=\"--level 0 --out shot.bmp\""; exit 2; }
	$(CARGO) run $(PROFILE) -j $(JOBS) --bin powder-capture -- $(CAPTURE_ARGS)

capture-list:
	$(CARGO) run $(PROFILE) -j $(JOBS) --bin powder-capture -- --list-levels

bench-busy:
	$(CARGO) test $(PROFILE) --lib -j $(JOBS) perf_bench_busy_world -- --ignored --nocapture

bench-empty:
	$(CARGO) test $(PROFILE) --lib -j $(JOBS) perf_bench_empty_world -- --ignored --nocapture

bench-baseline-busy:
	$(CARGO) test $(PROFILE) --lib -j $(JOBS) perf_bench_busy_baseline -- --ignored --nocapture

bench-baseline-empty:
	$(CARGO) test $(PROFILE) --lib -j $(JOBS) perf_bench_empty_baseline -- --ignored --nocapture

# The level tools live in their own cargo workspace but build into the root
# target/ (via CARGO_TARGET_DIR) so they reuse the engine's cached build
# instead of recompiling the engine and SDL3 from scratch.
# Pass extra tool flags with ARGS, e.g.:  make levels-playtest ARGS=--level 2
LEVELGEN := cd tools/levelgen && CARGO_TARGET_DIR=../../target $(CARGO) run $(PROFILE) -j $(JOBS) --

# The fast authoring loop: generator drift check + validate + headless
# playtest, all in one command (~1s after the first build).
levels-check:
	$(LEVELGEN) check $(ARGS)

levels-generate:
	$(LEVELGEN) generate $(ARGS)

levels-validate:
	$(LEVELGEN) validate $(ARGS)

levels-playtest:
	$(LEVELGEN) playtest $(ARGS)

levels-show:
	$(LEVELGEN) show $(ARGS)

# Full loop: regenerate levels from the builders, then validate and
# playtest everything.
levels-all:
	$(LEVELGEN) generate
	$(LEVELGEN) validate
	$(LEVELGEN) playtest

pyre-spec:
	$(LEVELGEN) playtest --pyre-spec

clean:
	$(CARGO) clean
	cd tools/levelgen && $(CARGO) clean