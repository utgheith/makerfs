# makerfs's build. `make help` says what's here.
#
#   PROFILE  release (the default) or debug: what build and install build
#   PREFIX   where install puts it (/opt/makerfs): PREFIX/bin
#   DESTDIR  put before PREFIX by install, for packaging (empty)

PROFILE ?= release
PREFIX ?= /opt/makerfs
DESTDIR ?=

ifeq ($(PROFILE),release)
  CARGO_PROFILE := --release
else ifeq ($(PROFILE),debug)
  CARGO_PROFILE :=
else
  $(error PROFILE is release or debug, not $(PROFILE))
endif

PROGRAMS := target/$(PROFILE)/makerfs tools/mdeps
INSTALL ?= install
PYTHON := src/fork.py tests/fuzz.py tools/mdeps example
ROUNDS ?= 100

.DEFAULT_GOAL := all
.PHONY: all build test e2e fuzz bench verify model install uninstall lint format clean help

all: build test ## build, then the unit tests

build: ## compile makerfs (PROFILE)
	cargo build $(CARGO_PROFILE)

test: ## the unit tests (cargo test)
	cargo test $(CARGO_PROFILE)

e2e: ## the end-to-end tests (tests/run.sh), and ROUNDS of random ones (tests/fuzz.py)
	tests/run.sh
	python3 tests/fuzz.py $(ROUNDS)

bench: ## how long things take (tests/bench.sh)
	tests/bench.sh

verify: ## verify src/verified_core.rs with Verus (tools/verus-prove.sh; VERUS, its binary)
	tools/verus-prove.sh

model: ## check the formal models (model/), and write them as Quint, model/TREE.qnt (scala-cli; quint, if it's there)
	scala-cli run --server=false model -- --quint model
	if command -v quint > /dev/null; then for f in model/*.qnt; do quint run --invariant=allInvariants --max-steps=40 --max-samples=3000 $$f || exit 1; done; fi

install: build ## install in PREFIX/bin
	$(INSTALL) -d $(DESTDIR)$(PREFIX)/bin
	$(INSTALL) -m 755 $(PROGRAMS) $(DESTDIR)$(PREFIX)/bin/

uninstall: ## remove what install put in PREFIX
	rm -f $(addprefix $(DESTDIR)$(PREFIX)/bin/,$(notdir $(PROGRAMS)))

lint: ## clippy; the Python: ruff's checks and format, and its types (mypy); the Scala's format
	cargo clippy $(CARGO_PROFILE) --all-targets
	ruff check $(PYTHON)
	ruff format --check $(PYTHON)
	if command -v scala-cli > /dev/null; then scala-cli fmt --check model; fi
	@# (one at a time: each is a program, or a maker, of its own)
	for f in src/fork.py tests/fuzz.py tools/mdeps example/*/\(maker\)/maker.py; do echo -n "$$f ... "; mypy --strict --python-version 3.12 "$$f" || exit 1; done

format: ## format the Rust (cargo fmt), the Python (ruff format) and the Scala (scala-cli fmt: scalafmt)
	cargo fmt
	ruff format $(PYTHON)
	scala-cli fmt model

clean: ## remove what's built (target/)
	cargo clean

help: ## this
	@echo "make [TARGET] [PROFILE=release|debug] [PREFIX=/opt/makerfs] [DESTDIR=] [ROUNDS=100]"
	@echo "  (now PROFILE=$(PROFILE) PREFIX=$(PREFIX))"
	@grep -E '^[a-z0-9_-]+:.*## ' $(MAKEFILE_LIST) | sed 's/:.*## /\t/' | awk -F'\t' '{printf "  %-10s %s\n", $$1, $$2}'
