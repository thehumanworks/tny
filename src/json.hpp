#pragma once
#include "yyjson.h"
#include <charconv>
#include <memory>
#include <stdexcept>
#include <string>
#include <string_view>
#include <vector>

namespace tny {
using std::string;
using std::string_view;
using std::to_string;
using std::vector;
using Error = std::runtime_error;

inline size_t number(string_view s) {
    size_t n = 0;
    auto [end, ec] = std::from_chars(s.data(), s.data() + s.size(), n);
    if (s.empty() || ec != std::errc{} || end != s.data() + s.size())
        throw Error("expected a nonnegative integer");
    return n;
}

// Only strings cross the wire or persist as untrusted text. All other fragments
// come from parsed documents, numeric conversions or static schema literals.
inline string quote(string_view s) {
    static constexpr char hex[] = "0123456789abcdef";
    string result;
    result.reserve(s.size() + 2);
    result += '"';
    for (unsigned char c : s) {
        if (c == '"' || c == '\\') result += '\\';
        if (c == '\n') result += "\\n";
        else if (c == '\r') result += "\\r";
        else if (c == '\t') result += "\\t";
        else if (c < 32) {
            result += "\\u00";
            result += hex[c >> 4];
            result += hex[c & 15];
        } else result += char(c);
    }
    result += '"';
    return result;
}

inline void append(string &list, string_view entry) {
    if (!list.empty()) list += ',';
    list += entry;
}

// A Value borrows from a single scoped, immutable document.
struct Value {
    yyjson_val *v = nullptr;
    explicit operator bool() const { return v; }
    Value operator[](const char *key) const { return {yyjson_obj_get(v, key)}; }
    Value at(size_t i) const { return {yyjson_arr_get(v, i)}; }
    bool array() const { return yyjson_is_arr(v); }
    bool object() const { return yyjson_is_obj(v); }
    bool is_string() const { return yyjson_is_str(v); }
    string str(string fallback = {}) const {
        const char *p = yyjson_get_str(v);
        if (!p) return fallback;
        if (strlen(p) != yyjson_get_len(v)) throw Error("NUL in text field");
        return p;
    }
    size_t count() const { return yyjson_arr_size(v); }
    size_t integer(size_t fallback = 0) const {
        if (!v) return fallback;
        if (!yyjson_is_uint(v) || yyjson_get_uint(v) > SIZE_MAX) throw Error("invalid integer");
        return yyjson_get_uint(v);
    }
    string dump() const {
        if (!v) return "null";
        std::unique_ptr<char, decltype(&free)> s(yyjson_val_write(v, 0, nullptr), free);
        if (!s) throw std::bad_alloc();
        return s.get();
    }
};
struct Doc : Value {
    std::unique_ptr<yyjson_doc, decltype(&yyjson_doc_free)> doc;
    explicit Doc(string_view s) : doc(yyjson_read(s.data(), s.size(), 0), yyjson_doc_free) {
        if (!doc) throw Error("invalid JSON");
        v = yyjson_doc_get_root(doc.get());
    }
};
} // namespace tny
