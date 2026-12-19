CXX ?= c++
CC ?= cc
BUILD ?= build
SRC := src
PREFIX ?= /usr/local
HOST_SHELL ?= /bin/sh
STRIP ?= strip
VERSION := $(shell sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' release.json)
CPPFLAGS += -D_POSIX_C_SOURCE=200809L -DTNY_VERSION='"$(VERSION)"' -DTNY_SHELL='"$(HOST_SHELL)"' -Iinclude -I$(SRC)
# Keep yyjson's VERSION file out of <version> lookup on case-insensitive filesystems.
CPPFLAGS += -iquote third_party/yyjson
OPT ?= -Os
COMMON = $(OPT) $(LTO) -fPIC -ffunction-sections -fdata-sections -MMD -MP -Wall -Wextra -Werror -fvisibility=hidden
LDFLAGS += $(LTO)
CFLAGS += -std=c11 $(COMMON)
CXXFLAGS += -std=c++20 $(COMMON) -fvisibility-inlines-hidden
LDLIBS += -pthread
CPPFLAGS += -DTNY_CURL='"$(CURL_LIB)"'
ifeq ($(shell uname),Darwin)
CPPFLAGS += -D_DARWIN_C_SOURCE
OPENSSL_PREFIX ?= $(shell brew --prefix openssl@3 2>/dev/null)
ifneq ($(OPENSSL_PREFIX),)
$(BUILD)/obj/oauth.o: CPPFLAGS += -I$(OPENSSL_PREFIX)/include
CRYPTO_FLAGS = -L$(OPENSSL_PREFIX)/lib
endif
CURL_LIB ?= /usr/lib/libcurl.4.dylib
GC = -Wl,-dead_strip
else
CURL_LIB ?= libcurl.so.4
LDLIBS += -ldl
GC = -Wl,--gc-sections
endif
CORE := $(addprefix $(BUILD)/obj/,host.o yyjson.o workspace.o session.o message.o provider.o turn.o)
BIN := $(BUILD)/classic/tny
RUST_BIN := target/debug/tny
.PHONY: all clean classic rust rust-check rust-test rust-lint verify-dispatch test-classic install-classic
all: rust
rust:
	cargo build --release --locked -p tny
	install -d $(BUILD)
	install -m755 target/release/tny $(BUILD)/tny
classic: $(BIN)
$(BIN): $(CORE) $(addprefix $(BUILD)/obj/,main.o composer.o models.o tui.o signin.o oauth.o)
	@mkdir -p $(@D)
	$(CXX) $(LDFLAGS) $(EXEFLAGS) $(GC) -o $@ $(filter %.o %.cpp,$^) $(LDLIBS) $(CRYPTO_FLAGS) -lcrypto
	$(STRIP) $@
$(BUILD)/obj:
	mkdir -p $@
$(BUILD)/obj/%.o: $(SRC)/%.cpp Makefile release.json | $(BUILD)/obj
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) -c -o $@ $<
$(BUILD)/obj/%.o: $(SRC)/%.c Makefile | $(BUILD)/obj
	$(CC) $(CPPFLAGS) $(CFLAGS) -c -o $@ $<
$(BUILD)/obj/yyjson.o: third_party/yyjson/yyjson.c Makefile | $(BUILD)/obj
	$(CC) $(CPPFLAGS) $(CFLAGS) -c -o $@ $<
clean:
	rm -rf $(BUILD)
-include $(wildcard $(BUILD)/obj/*.d $(BUILD)/*.d)

ifeq ($(shell uname),Darwin)
LIB := $(BUILD)/libtny.dylib
LINK_SHARED := -dynamiclib -Wl,-exported_symbols_list,abi/libtny.exports.macos -Wl,-install_name,@rpath/libtny.dylib
else
LIB := $(BUILD)/libtny.so.1
LINK_SHARED := -shared -Wl,--version-script=abi/libtny.map -Wl,-soname,libtny.so.1
endif
.PHONY: lib
lib: $(LIB)
$(LIB): abi/libtny.map abi/libtny.exports.macos $(CORE) $(BUILD)/obj/library.o $(BUILD)/obj/records.o
	$(CXX) $(LDFLAGS) $(LINK_SHARED) $(GC) -o $@ $(filter %.o %.cpp,$^) $(LDLIBS)

CONSUMERS := $(addprefix $(BUILD)/,capacity_boundaries current_consumer current_v2_consumer current_v3_consumer)
RPATH := -Wl,-rpath,$(abspath $(BUILD))
$(BUILD)/core: tests/core.cpp $(CORE)
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(LDFLAGS) $(EXEFLAGS) -o $@ $(filter %.o %.cpp,$^) $(LDLIBS)
$(CONSUMERS): $(BUILD)/%: tests/abi/%.c $(LIB)
	$(CC) $(CPPFLAGS) $(CFLAGS) $(LDFLAGS) $(EXEFLAGS) $(RPATH) -o $@ $< $(LIB)
$(BUILD)/cpp-client: tests/abi/current_consumer.cpp $(LIB)
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) $(LDFLAGS) $(EXEFLAGS) $(RPATH) -o $@ $< $(LIB)
$(BUILD)/client: tests/client.c $(LIB)
	$(CC) $(CPPFLAGS) $(CFLAGS) $(LDFLAGS) $(EXEFLAGS) $(RPATH) -o $@ $< $(LIB)

.PHONY: test quality format size
test: test-classic rust-test
test-classic: $(BIN) $(BUILD)/core $(CONSUMERS) $(BUILD)/cpp-client $(BUILD)/client
	$(BUILD)/core
	@for exe in $(CONSUMERS) $(BUILD)/cpp-client; do $$exe "$(CURDIR)" http://127.0.0.1:1/v1 || exit $$?; done
	TNY_BINARY=$(BIN) node tests/harness.mjs $(BUILD)
	SHELL=$(HOST_SHELL) node tests/signin.mjs $(dir $(BIN))
quality: test lint analyze
TIDY = clang-tidy --quiet --warnings-as-errors='*' --header-filter='src/.*' \
	--checks='-*,clang-analyzer-core.*,clang-analyzer-unix.*,clang-analyzer-cplusplus.*,bugprone-use-after-move,bugprone-dangling-handle'
.PHONY: analyze
analyze:
	$(TIDY) $(SRC)/*.c -- -std=c11 $(CPPFLAGS)
	$(TIDY) $(SRC)/*.cpp -- -std=c++20 $(CPPFLAGS) $(if $(OPENSSL_PREFIX),-I$(OPENSSL_PREFIX)/include)
lint: lint-ast
	clang-format --dry-run --Werror $(SRC)/* tests/core.cpp tests/client.c tests/formal/*.c
	ruff check tests nix/notices.py
	ruff format --check tests nix/notices.py
	shellcheck .githooks/pre-commit tests/formal/dispatch.sh
	actionlint
format:
	clang-format -i $(SRC)/* tests/core.cpp tests/client.c tests/formal/*.c
size: rust
	wc -c $(BUILD)/tny

.PHONY: install install-lib leaks
install: rust
	install -d $(DESTDIR)$(PREFIX)/bin
	install -m755 $(BUILD)/tny $(DESTDIR)$(PREFIX)/bin/tny
install-classic: $(BIN)
	install -d $(DESTDIR)$(PREFIX)/bin
	install -m755 $< $(DESTDIR)$(PREFIX)/bin/tny
install-lib: $(LIB)
	install -d $(DESTDIR)$(PREFIX)/lib/pkgconfig $(DESTDIR)$(PREFIX)/include/tny
	install -m755 $< $(DESTDIR)$(PREFIX)/lib/
	install -m644 include/tny/tny.h $(DESTDIR)$(PREFIX)/include/tny/
	sed 's|@PREFIX@|$(PREFIX)|;s|@VERSION@|$(VERSION)|' libtny.pc.in >$(DESTDIR)$(PREFIX)/lib/pkgconfig/libtny.pc
ifeq ($(shell uname),Linux)
	ln -sf libtny.so.1 $(DESTDIR)$(PREFIX)/lib/libtny.so
endif

SANITIZE = ASAN_OPTIONS=detect_leaks=1 UBSAN_OPTIONS=halt_on_error=1 $(MAKE) BUILD=build-san STRIP=: OPT="-O1 -g -fno-omit-frame-pointer -fsanitize=address,undefined" LDFLAGS="-fsanitize=address,undefined" EXEFLAGS="-no-pie"
.PHONY: lint lint-ast verify-completion test-composer test-ssh-loopback test-workspace
.PHONY: test-intent test-media test-rex bench-composer bench-classic leaks-workspace valgrind rust-valgrind pre-commit hooks
leaks:
	$(SANITIZE) test-classic
# Both targets use build-san. Serialize their recursive makes when requested together.
leaks-workspace: $(filter leaks,$(MAKECMDGOALS))
	$(SANITIZE) test-composer test-ssh-loopback

lint-ast:
	ast-grep test --skip-snapshot-tests
	ast-grep scan src $(wildcard crates)

verify-completion:
	@set -eu; dir=$$(mktemp -d); trap 'rm -rf "$$dir"' EXIT; \
		$(CC) -std=c11 -Isrc tests/formal/index_transitions.c -o "$$dir/emit"; \
		"$$dir/emit" > "$$dir/CompiledIndex.tla"; \
		cp tests/formal/Completion.tla tests/formal/Completion.cfg "$$dir/"; \
		cd "$$dir"; tlc -workers 1 -cleanup Completion

test-composer: $(BIN)
	python3 tests/workspace.py $(BIN)
test-ssh-loopback: $(BIN)
	python3 tests/workspace.py $(BIN) --ssh
test-workspace: lint verify-completion test-composer test-ssh-loopback

bench-composer: rust
	python3 tests/bench/composer.py $(BUILD)/tny
bench-classic: $(BIN)
	python3 tests/bench/composer.py $(BIN)

# Opt in explicitly. Uses a real API key and incurs charges.
test-intent:
	cargo build --locked -p tny
	python3 tests/live_intent.py $(RUST_BIN)
test-media:
	cargo build --locked -p tny
	python3 tests/live_media.py $(RUST_BIN)

test-rex:
	cargo build --locked -p tny
	python3 tests/rex.py $(RUST_BIN)

rust-lint:
	cargo fmt --all --check
	cargo clippy --workspace --locked --all-targets -- -D warnings
rust-test:
	cargo test --locked --workspace
	cargo build --locked -p tny
	node tests/harness.mjs target/debug --rust
	SHELL=$(HOST_SHELL) node tests/signin.mjs target/debug --rust
	python3 tests/programmable.py $(RUST_BIN)
	python3 tests/kitty.py $(RUST_BIN)
verify-dispatch:
	sh tests/formal/dispatch.sh
rust-check: rust-lint verify-dispatch rust-test $(BIN)
	python3 tests/upgrade.py $(RUST_BIN) $(BIN)
	python3 tests/workspace.py $(RUST_BIN)
	python3 tests/workspace.py $(RUST_BIN) --ssh
	python3 tests/kitty.py $(RUST_BIN) --ssh

MEMCHECK := valgrind --quiet --leak-check=full --errors-for-leak-kinds=definite,indirect,possible --error-exitcode=98
valgrind: $(BIN) $(BUILD)/core
	$(MEMCHECK) $(BUILD)/core
	@set -eu; dir=$$(mktemp -d); trap 'cat "$$dir"/*.log 2>/dev/null || :; rm -rf "$$dir"' EXIT; \
		TNY_MEMCHECK="$(MEMCHECK) --log-file=$$dir/%p.log" python3 tests/workspace.py $(BIN)

rust-valgrind:
	cargo build --locked -p tny
	TNY_MEMCHECK="$(MEMCHECK)" python3 tests/programmable.py $(RUST_BIN) --controller

pre-commit: lint verify-completion test-composer rust-lint verify-dispatch rust-test
hooks:
	@path=$$(git config --get core.hooksPath || true); \
		case "$$path" in ''|.githooks) git config --local core.hooksPath .githooks ;; \
		*) echo "existing core.hooksPath: $$path" >&2; exit 1 ;; esac
