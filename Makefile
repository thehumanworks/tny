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
COMMON = $(OPT) -fPIC -ffunction-sections -fdata-sections -MMD -MP -Wall -Wextra -Werror -fvisibility=hidden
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
CORE := $(addprefix $(BUILD)/obj/,host.o yyjson.o session.o message.o provider.o turn.o)
BIN := $(BUILD)/tny
.PHONY: all clean
all: $(BIN)
$(BIN): $(CORE) $(addprefix $(BUILD)/obj/,main.o signin.o oauth.o)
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
test: $(BIN) $(BUILD)/core $(CONSUMERS) $(BUILD)/cpp-client $(BUILD)/client
	$(BUILD)/core
	@for exe in $(CONSUMERS) $(BUILD)/cpp-client; do $$exe "$(CURDIR)" http://127.0.0.1:1/v1 || exit $$?; done
	node tests/harness.mjs $(BUILD)
	SHELL=$(HOST_SHELL) node tests/signin.mjs $(BUILD)
quality: test
	clang-format --dry-run --Werror $(SRC)/* tests/core.cpp tests/client.c
format:
	clang-format -i $(SRC)/* tests/core.cpp tests/client.c
size: $(BIN)
	wc -c $(BIN)

.PHONY: install install-lib leaks
install: $(BIN)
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

leaks:
	ASAN_OPTIONS=detect_leaks=1 UBSAN_OPTIONS=halt_on_error=1 $(MAKE) test BUILD=build-san STRIP=: OPT="-O1 -g -fno-omit-frame-pointer -fsanitize=address,undefined" LDFLAGS="-fsanitize=address,undefined" EXEFLAGS="-no-pie"
