#pragma once
#include "tny.hpp"

namespace tny {
string encode(string_view value);
struct Grant {
    string client, nonce, form;
};
Grant authorize(const string &issuer, const string &host, Value account, bool browser,
                const std::function<bool()> &cancelled);
Doc identity(const string &token, const string &issuer, const string &client, const string &nonce);
} // namespace tny
