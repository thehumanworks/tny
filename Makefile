PREFIX ?= /usr/local
BUILD ?= build
CARGO_TARGET_DIR ?= target
BIN = $(CARGO_TARGET_DIR)/debug/tny
UI = $(CARGO_TARGET_DIR)/debug/tny-ui

.PHONY: all debug size install format lint test verify-dispatch test-ssh quality pre-commit hooks
.PHONY: verify-panel verify-screen verify-verus test-ssh-pty test-rex test-intent test-media valgrind bench-composer

all:
	cargo build --locked --release -p tny -p tny-ui --bins
	install -d $(BUILD)
	install -m755 $(CARGO_TARGET_DIR)/release/tny $(BUILD)/tny
	install -m755 $(CARGO_TARGET_DIR)/release/tny-ui $(BUILD)/tny-ui
size: all
	wc -c $(BUILD)/tny $(BUILD)/tny-ui
install: all
	install -d $(DESTDIR)$(PREFIX)/bin
	install -m755 $(BUILD)/tny $(DESTDIR)$(PREFIX)/bin/tny
	install -m755 $(BUILD)/tny-ui $(DESTDIR)$(PREFIX)/bin/tny-ui

debug:
	cargo build --locked -p tny -p tny-ui --bins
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
	shellcheck .githooks/pre-commit tests/formal/*.sh
	actionlint
verify-dispatch:
	sh tests/formal/dispatch.sh

verify-panel:
	sh tests/formal/panel.sh
verify-screen:
	sh tests/formal/screen.sh
verify-verus:
	verus --crate-type lib crates/ui/src/card/navigation.rs

test: debug
	cargo test --locked --workspace
	cargo test --locked -p tny-ui --no-default-features
	python3 tests/ui.py $(UI)
	node tests/harness.mjs $(dir $(BIN))
	node tests/signin.mjs $(dir $(BIN))
	python3 tests/programmable.py $(BIN)
	python3 tests/kitty.py $(BIN)
	python3 tests/workspace.py $(BIN)
	python3 tests/streaming.py $(BIN)
test-ssh: debug
	python3 tests/workspace.py $(BIN) --ssh
	python3 tests/kitty.py $(BIN) --ssh
# This exercises the whole TUI through ssh -tt. It requires sshd to be able
# to allocate a PTY, unlike the remote-workspace tests above.
test-ssh-pty: debug
	python3 tests/streaming.py $(BIN) --ssh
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

pre-commit: lint verify-dispatch verify-panel verify-screen test
quality: pre-commit test-ssh
hooks:
	@path=$$(git config --get core.hooksPath || true); \
		case "$$path" in ''|.githooks) git config --local core.hooksPath .githooks ;; \
		*) echo "existing core.hooksPath: $$path" >&2; exit 1 ;; esac
