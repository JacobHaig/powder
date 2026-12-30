# ============================================================================
# Powder - developer command reference
# ----------------------------------------------------------------------------
# Run `make` (or `make help`) to list every target.
#
#   JOBS   parallel cargo jobs, default 3.   Override:  make build JOBS=6
#
# Benchmarks are timing-sensitive: give the PC a quiet window (close other
# builds and heavy apps) or the numbers skew high.
#
# Startup state hooks read by the game binary:
#   POWDER_SMOKE_LEVEL=<n>      boot straight into campaign level <n> (0-based)
#   POWDER_SMOKE_LEVELSELECT=1  boot into the level-select screen
#   POWDER_SMOKE_SANDBOX=1      boot into sandbox mode
# ============================================================================

JOBS    ?= 3
CARGO   := cargo
PROFILE := --release

.PHONY: help build debug check fmt clippy test test-lib test-bin \
        run sandbox level-select level \
        bench-busy bench-empty bench-baseline-busy bench-baseline-empty \
        levels-generate levels-validate levels-playtest pyre-spec \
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
	@echo "  Benchmarks  (quiet PC recommended)"
	@echo "    make bench-busy             busy-world tick benchmark"
	@echo "    make bench-empty            empty-world tick benchmark"
	@echo "    make bench-baseline-busy    baseline busy (dirty-chunk skip off)"
	@echo "    make bench-baseline-empty   baseline empty (dirty-chunk skip off)"
	@echo ""
	@echo "  Level tools  (tools/levelgen)"
	@echo "    make levels-generate       regenerate levels/*.json (deterministic)"
	@echo "    make levels-validate       validate level JSONs against the schema"
	@echo "    make levels-playtest       headless playtest of every level"
	@echo "    make pyre-spec             run the L3 spec-lattice baseline experiment"
	@echo ""
	@echo "  Clean"
	@echo "    make clean                cargo clean (root + levelgen)"
	@echo ""
	@echo "  Examples"
	@echo "    make build JOBS=6         build with 6 parallel jobs"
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
levels-generate:
	cd tools/levelgen && CARGO_TARGET_DIR=../../target $(CARGO) run $(PROFILE) -j $(JOBS) -- generate

levels-validate:
	cd tools/levelgen && CARGO_TARGET_DIR=../../target $(CARGO) run $(PROFILE) -j $(JOBS) -- validate

levels-playtest:
	cd tools/levelgen && CARGO_TARGET_DIR=../../target $(CARGO) run $(PROFILE) -j $(JOBS) -- playtest

pyre-spec:
	cd tools/levelgen && CARGO_TARGET_DIR=../../target $(CARGO) run $(PROFILE) -j $(JOBS) -- playtest --pyre-spec

clean:
	$(CARGO) clean
	cd tools/levelgen && $(CARGO) clean