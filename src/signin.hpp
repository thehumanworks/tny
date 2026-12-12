#pragma once
#include "tny.hpp"

namespace tny {
inline constexpr char openai_base[] = "https://api.openai.com/v1";

enum class LoginMode { browser, no_browser, device };

struct AuthResponse {
    long status = 0;
    string body;
};
AuthResponse auth_request(const string &url, const string &form = {});

// CLI only. Never pass plan credentials to a custom provider or Chat Completions.
class ChatGPT {
    const Config &cfg;
    string issuer = "https://auth.openai.com", endpoint = openai_base;
    fs::path state;
    string selected() const;
    fs::path record(const string &name) const;
    bool eligible() const;

  public:
    explicit ChatGPT(const Config &);
    string status() const;
    void login(string name, LoginMode mode, const std::function<bool()> &cancelled) const;
    void logout(bool forget) const;
    std::function<string()> credentials() const;
};
} // namespace tny
