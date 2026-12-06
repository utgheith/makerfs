# makerfs's build. `make help` says what's here.
#
#   PROFILE  release (the default) or debug: what build and install build
#   PREFIX   where install puts it (/opt/makerfs): PREFIX/bin, the
#            programs; PREFIX/lib/systemd/user, the unit; PREFIX/share/makerfs,
#            the env file's template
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

BINARY := target/$(PROFILE)/makerfs
# (the tools that stand alone: mpod runs a checkout's, so isn't here)
TOOLS := tools/mstop tools/mtop tools/mstat tools/mdeps tools/mtree tools/mrmdir
INSTALL ?= install
# the Python: the makers' library, the tools (most with no .py, so named),
# and the example's makers (see ruff.toml for what's left out)
# the Scala: the formats' schema and generator, and the formal models
SCALA := schema model
PYTHON := py/makerfs.py tools/mconfig.py tools/mformats.py $(TOOLS) tools/mpod tools/msetup example

.DEFAULT_GOAL := all
.PHONY: all build test e2e verify schema model install uninstall lint format clean help

all: build test ## build, then the unit tests

build: ## compile makerfs (PROFILE)
	cargo build $(CARGO_PROFILE)

test: ## the unit tests (cargo test)
	cargo test $(CARGO_PROFILE)

e2e: ## the end-to-end tests (tests/run.sh, on the debug build)
	cargo build
	tests/run.sh

verify: ## verify src/verified_core.rs with Verus (tools/verus-prove.sh; VERUS, its binary)
	tools/verus-prove.sh

schema: ## generate the formats' bindings, src/formats.rs and tools/mformats.py (formatted by ruff), from schema/formats.scala (scala-cli, ruff)
	scala-cli run --server=false schema

model: ## check the formal models (model/), and write them as Quint, model/TREE.qnt (scala-cli; quint, if it's there)
	scala-cli run --server=false model -- --quint model
	if command -v quint > /dev/null; then for f in model/*.qnt; do quint run --invariant=allInvariants --max-steps=40 --max-samples=3000 $$f || exit 1; done; fi

install: build ## install in PREFIX: bin/, lib/systemd/user/, share/makerfs/
	$(INSTALL) -d $(DESTDIR)$(PREFIX)/bin $(DESTDIR)$(PREFIX)/lib/systemd/user $(DESTDIR)$(PREFIX)/share/makerfs
	$(INSTALL) -m 755 $(BINARY) $(TOOLS) $(DESTDIR)$(PREFIX)/bin/
	@# (what the tools import, and each one's settings, beside them: see
	@# tools/mconfig.py, and the formats' bindings, tools/mformats.py; and
	@# makerfs's, beside it: src/main.rs, settings)
	$(INSTALL) -m 644 tools/mconfig.py tools/mformats.py makerfs.toml $(addsuffix .toml,$(TOOLS)) $(DESTDIR)$(PREFIX)/bin/
	sed 's|@PREFIX@|$(PREFIX)|g' tools/systemd/makerfs.service > $(DESTDIR)$(PREFIX)/lib/systemd/user/makerfs.service.new
	chmod 644 $(DESTDIR)$(PREFIX)/lib/systemd/user/makerfs.service.new
	mv $(DESTDIR)$(PREFIX)/lib/systemd/user/makerfs.service.new $(DESTDIR)$(PREFIX)/lib/systemd/user/makerfs.service
	$(INSTALL) -m 644 tools/systemd/makerfs.env $(DESTDIR)$(PREFIX)/share/makerfs/
	@echo "installed in $(DESTDIR)$(PREFIX); a running makerfs goes on as it was until it's restarted"

uninstall: ## remove what install put in PREFIX
	rm -f $(addprefix $(DESTDIR)$(PREFIX)/bin/,makerfs makerfs.toml $(notdir $(TOOLS)) $(addsuffix .toml,$(notdir $(TOOLS))) mconfig.py mformats.py)
	rm -f $(DESTDIR)$(PREFIX)/lib/systemd/user/makerfs.service $(DESTDIR)$(PREFIX)/share/makerfs/makerfs.env

lint: ## clippy; the Python: ruff's checks and format, and its types (tools/typecheck.sh); the Scala's format
	cargo clippy $(CARGO_PROFILE) --all-targets
	ruff check $(PYTHON)
	ruff format --check $(PYTHON)
	scala-cli fmt --check $(SCALA)
	tools/typecheck.sh
	@# (one at a time: mypy takes scripts with no .py as one module each)
	@# (MYPYPATH: the tools import mconfig.py, from beside them)
	for t in $(TOOLS) tools/mpod tools/msetup tools/mconfig.py tools/mformats.py; do echo -n "$$t ... ";  MYPYPATH=tools mypy --strict $$t || exit 1; done

format: ## format the Rust (cargo fmt), the Python (ruff format) and the Scala (scala-cli fmt: scalafmt)
	cargo fmt
	ruff format $(PYTHON)
	scala-cli fmt $(SCALA)

clean: ## remove what's built (target/)
	cargo clean

help: ## this
	@echo "make [TARGET] [PROFILE=release|debug] [PREFIX=/opt/makerfs] [DESTDIR=]"
	@echo "  (now PROFILE=$(PROFILE) PREFIX=$(PREFIX))"
	@grep -E '^[a-z0-9_-]+:.*## ' $(MAKEFILE_LIST) | sed 's/:.*## /\t/' | awk -F'\t' '{printf "  %-10s %s\n", $$1, $$2}'
