PREFIX ?= /usr/local
BUILD ?= build
CARGO_TARGET_DIR ?= target
BIN = $(CARGO_TARGET_DIR)/debug/tny
UI = $(CARGO_TARGET_DIR)/debug/tny-ui

.PHONY: all debug size install format lint test verify-dispatch verify-help test-ssh quality pre-commit hooks
.PHONY: verify-panel verify-screen verify-steer verify-jobs verify-cache verify-concurrency verify-verus test-ssh-pty test-rex test-intent test-media valgrind bench-composer
.PHONY: ui-preflight ui-fast ui-host-prepare ui-host-check ui-emulators ui-cross ui-bench
.PHONY: ui-package-check ui-release ui-release-resume ui-publish ui-publish-dry-run mutants

# Keep the standalone loop independent of Tiny, credentials and live models.
ui-preflight:
	@for tool in git python3 cargo rustc node; do \
		command -v "$$tool" >/dev/null || { echo "missing $$tool, run nix develop" >&2; exit 1; }; \
		"$$tool" --version || exit 1; \
	done
	@git rev-parse --verify HEAD
	@cargo metadata --locked --no-deps --format-version 1 >/dev/null

ui-fast: ui-preflight
	python3 tests/test_ui_checkpoint.py
	python3 tests/test_ui_release.py
	cargo test --locked -p tny-ui
	cargo test --locked -p tny-ui --no-default-features
	cargo build --locked -p tny-ui --bin tny-ui
	node integrations/editor/test.mjs $(UI)
	python3 -B tests/ui_bridge.py $(UI)
	python3 -B tests/ui_mcp.py $(UI)
	python3 -B tests/ui_install.py $(UI)

ui-host-prepare:
	python3 -u -B tests/ui_hosts.py $(UI) $(BIN) --prepare

ui-host-check: debug
	python3 -u -B tests/ui_hosts.py $(UI) $(BIN) --captures .cache/ui/captures

ui-emulators:
	cargo build --locked -p tny-ui --bin tny-ui
	python3 -u -B tests/ui_emulators.py $(UI)

ui-cross:
	@set -eu; \
	if [ -n "$(UI_CROSS_BIN)" ]; then export PATH="$(UI_CROSS_BIN):$$PATH"; fi; \
	rustc --version; \
	export CARGO_TARGET_DIR="$(CURDIR)/.cache/ui/cross"; \
	for target in x86_64-pc-windows-gnu aarch64-apple-darwin wasm32-unknown-unknown; do \
		echo "Portable core on $$target"; \
		cargo check --locked -p tny-ui --target "$$target" --lib --no-default-features; \
		if [ "$$target" != wasm32-unknown-unknown ]; then \
			echo "Default build on $$target"; \
			cargo check --locked -p tny-ui --target "$$target"; \
		fi; \
	done

ui-bench:
	cargo build --locked --release -p tny-ui --bin tny-ui --example ui_bench
	$(CARGO_TARGET_DIR)/release/examples/ui_bench
	python3 -B tests/ui_bench.py $(CARGO_TARGET_DIR)/release/tny-ui

ui-package-check:
	python3 -u -B tests/ui_package.py

ui-release:
	python3 -u -B tests/ui_release.py

ui-release-resume:
	python3 -u -B tests/ui_release.py --resume

# Explicit maintainer entry points. No build or verification target depends on upload.
ui-publish ui-publish-dry-run:
	@changes="$$(git status --porcelain --untracked-files=normal)" || exit 1; \
		test -z "$$changes" || { echo "Publish from a clean checkout." >&2; exit 1; }
	cargo publish --locked --registry crates-io -p tny-ui $(if $(filter ui-publish-dry-run,$@),--dry-run)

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
	ruff check tests nix .github/release-version.py
	ruff format --check tests nix .github/release-version.py
	ruff check integrations/handoff/tny-review
	ruff format --check integrations/handoff/tny-review
	shellcheck .githooks/pre-commit tests/formal/*.sh .github/publish-tiny.sh
	# The pinned actionlint predates GitHub's FIFO concurrency option.
	grep -qx '      queue: max' .github/workflows/ci.yml
	actionlint -ignore '^unexpected key "queue" for "concurrency" section\.'
verify-dispatch:
	sh tests/formal/dispatch.sh
	sh tests/formal/goals.sh

verify-help: debug
	sh tests/formal/help.sh $(BIN)
verify-concurrency:
	sh tests/formal/concurrency.sh
verify-panel:
	sh tests/formal/panel.sh
verify-screen:
	sh tests/formal/screen.sh
verify-steer:
	sh tests/formal/steer.sh
verify-jobs:
	sh tests/formal/jobs.sh
	sh tests/formal/witness.sh
	sh tests/formal/mcp-client.sh
verify-cache: debug
	sh tests/formal/cache.sh $(dir $(BIN))
verify-verus:
	verus --crate-type lib crates/ui/src/card/navigation.rs
	verus --crate-type lib crates/tny/src/tui/light_table/geometry.rs

test: debug
	python3 tests/test_ui_checkpoint.py
	python3 tests/test_ui_release.py
	cargo test --locked --workspace
	cargo test --locked -p tny-ui --no-default-features
	python3 tests/ui.py $(UI)
	node integrations/editor/test.mjs $(UI)
	python3 -B tests/ui_view.py $(UI)
	python3 -B tests/ui_bridge.py $(UI)
	python3 -B tests/ui_mcp.py $(UI)
	python3 -B tests/ui_replay.py $(UI)
	python3 -B tests/tiny_ui.py $(BIN)
	node tests/harness.mjs $(dir $(BIN))
	node tests/signin.mjs $(dir $(BIN))
	python3 tests/programmable.py $(BIN)
	python3 -B tests/delegation.py $(BIN)
	python3 -B tests/witness.py $(BIN)
	python3 -B tests/agent_mcp.py $(BIN)
	python3 -B tests/mcp_install.py $(BIN)
	python3 -B tests/mcp_client.py $(BIN)
	python3 -B tests/goals.py $(BIN)
	python3 tests/kitty.py $(BIN)
	python3 tests/workspace.py $(BIN)
	python3 tests/streaming.py $(BIN)
	python3 tests/steering.py $(BIN)
test-ssh: debug
	python3 -B tests/goals.py $(BIN) --ssh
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
		python3 tests/streaming.py $(BIN); \
		python3 tests/steering.py $(BIN)

# Takes hours, so no other target runs it. SINCE=main tests only changed code.
# A mutated program can delete or write anywhere, hence the throwaway HOME,
# which also holds the copies that cargo-mutants builds and removes. It stays
# behind in /tmp: under target/ the tests would find this repository around
# their own temporary folders and fail.
MUTANTS_JOBS ?= 4
mutants:
	@set -eu; dir=$$(mktemp -d /tmp/tny-mutants.XXXXXX); \
		$(if $(SINCE),cp -p "$$(git rev-parse --git-path index)" "$$dir/index"; GIT_INDEX_FILE="$$dir/index" git add -N .; \
			GIT_INDEX_FILE="$$dir/index" git -c core.quotePath=false diff --merge-base $(SINCE) --default-prefix --no-color --no-ext-diff --no-textconv >"$$dir/diff";) \
		export CARGO_HOME="$${CARGO_HOME:-$$HOME/.cargo}" HOME="$$dir" TMPDIR="$$dir" CARGO_INCREMENTAL=1; \
		unset CARGO_TARGET_DIR; \
		cargo mutants --workspace --jobs $(MUTANTS_JOBS) $(if $(SINCE),--in-diff "$$dir/diff")

pre-commit: lint verify-dispatch verify-help verify-panel verify-screen verify-steer verify-jobs verify-cache verify-concurrency test
quality: pre-commit test-ssh
hooks:
	@path=$$(git config --get core.hooksPath || true); \
		case "$$path" in ''|.githooks) git config --local core.hooksPath .githooks ;; \
		*) echo "existing core.hooksPath: $$path" >&2; exit 1 ;; esac
