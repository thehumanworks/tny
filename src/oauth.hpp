#pragma once
#include "signin.hpp"

namespace tny {
string encode(string_view value);
struct Grant {
    string client, nonce, form;
};
// Only an explicit '+' at a saved account's callback prompt requests a new registration.
std::optional<Grant> authorize(const string &issuer, const string &host, Value account,
                               LoginMode mode, const std::function<bool()> &cancelled);
Doc identity(const string &token, const string &issuer, const string &client, const string &nonce);
} // namespace tny
