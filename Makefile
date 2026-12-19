PREFIX ?= /usr/local
BUILD ?= build
CARGO_TARGET_DIR ?= target
BIN = $(CARGO_TARGET_DIR)/debug/tny

.PHONY: all debug size install format lint test verify-dispatch test-ssh quality pre-commit hooks
.PHONY: test-rex test-intent test-media valgrind bench-composer

all:
	cargo build --locked --release -p tny
	install -d $(BUILD)
	install -m755 $(CARGO_TARGET_DIR)/release/tny $(BUILD)/tny
size: all
	wc -c $(BUILD)/tny
install: all
	install -d $(DESTDIR)$(PREFIX)/bin
	install -m755 $(BUILD)/tny $(DESTDIR)$(PREFIX)/bin/tny

debug:
	cargo build --locked -p tny
format:
	cargo fmt --all
	ruff format tests nix
lint:
	cargo fmt --all --check
	cargo clippy --workspace --locked --all-targets -- -D warnings
	ast-grep test --skip-snapshot-tests
	ast-grep scan crates
	ruff check tests nix
	ruff format --check tests nix
	shellcheck .githooks/pre-commit tests/formal/dispatch.sh
	actionlint
verify-dispatch:
	sh tests/formal/dispatch.sh

test: debug
	cargo test --locked --workspace
	node tests/harness.mjs $(dir $(BIN))
	node tests/signin.mjs $(dir $(BIN))
	python3 tests/programmable.py $(BIN)
	python3 tests/kitty.py $(BIN)
	python3 tests/workspace.py $(BIN)
	python3 tests/streaming.py $(BIN)
test-ssh: debug
	python3 tests/workspace.py $(BIN) --ssh
	python3 tests/kitty.py $(BIN) --ssh
test-rex: debug
	python3 tests/rex.py $(BIN)

# Explicit opt-in. These call paid OpenAI endpoints.
test-intent: debug
	python3 tests/live_intent.py $(BIN)
test-media: debug
	python3 tests/live_media.py $(BIN)
bench-composer: all
	python3 tests/bench/composer.py $(BUILD)/tny
MEMCHECK := valgrind --quiet --leak-check=full --errors-for-leak-kinds=definite,indirect,possible --error-exitcode=98
valgrind: debug
	TNY_MEMCHECK="$(MEMCHECK)" python3 tests/programmable.py $(BIN) --valgrind
	@set -eu; dir=$$(mktemp -d); trap 'cat "$$dir"/*.log 2>/dev/null || :; rm -rf "$$dir"' EXIT; \
		export TNY_MEMCHECK="$(MEMCHECK) --log-file=$$dir/%p.log"; \
		python3 tests/workspace.py $(BIN); \
		python3 tests/streaming.py $(BIN)

pre-commit: lint verify-dispatch test
quality: pre-commit test-ssh
hooks:
	@path=$$(git config --get core.hooksPath || true); \
		case "$$path" in ''|.githooks) git config --local core.hooksPath .githooks ;; \
		*) echo "existing core.hooksPath: $$path" >&2; exit 1 ;; esac
