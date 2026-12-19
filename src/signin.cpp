#include "signin.hpp"
#include "oauth.hpp"
#include <iostream>
#include <sstream>
#include <unistd.h>

namespace tny {
ChatGPT::ChatGPT(const Config &c) : cfg(c), state(cfg.state) {
    // Tests can only use a loopback issuer, with a separate store and API root.
    const char *url = getenv("TNY_OPENAI_OAUTH_ISSUER");
    if (!url || !*url || issuer == url) return;
    issuer = url;
    constexpr string_view loopback = "http://127.0.0.1:";
    if (!issuer.starts_with(loopback)) throw Error("invalid OpenAI issuer");
    auto port = issuer.substr(loopback.size());
    if (port.size() > 5 || !number(port) || number(port) > 65535)
        throw Error("invalid OpenAI issuer");
    state /= "loopback-" + port;
    endpoint = issuer + "/v1";
}

bool ChatGPT::eligible() const {
    return cfg.provider == "openai" && !cfg.chat && cfg.base == endpoint;
}
string ChatGPT::selected() const {
    string name = optional_file(state / "openai-account");
    return name.empty() ? "default" : name;
}
fs::path ChatGPT::record(const string &name) const {
    if (name.empty() || name.size() > 64 ||
        name.find_first_not_of(
            "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-") != string::npos)
        throw Error("use letters, digits, - or _ for a ChatGPT account");
    return name == "default" ? state / "openai-auth.json"
                             : state / "openai-accounts" / (name + ".json");
}

static Doc load(const fs::path &file, const string &issuer) {
    if (!fs::exists(file)) return Doc("{}");
    Doc data(read_file(file));
    auto id = data["client_id"].str();
    if (data["issuer"].str() != issuer || id.empty() || id == "dynamic_agent_client" ||
        data["subject"].str().empty())
        throw Error("invalid ChatGPT registration");
    return data;
}
static bool granted(Value scopes) {
    for (size_t i = 0; i < scopes.count(); ++i)
        if (scopes.at(i).str() == "chatgpt.tokens.use.direct") return true;
    return false;
}
string ChatGPT::status() const {
    if (!cfg.key.empty()) return "API key";
    if (!eligible()) return "API key required";
    auto name = selected();
    auto data = load(record(name), issuer);
    if (data["access_token"].str().empty()) return "/login  Continue with ChatGPT";
    return "ChatGPT (" + name + ")" + (granted(data["scopes"]) ? "" : "  plan access disabled");
}

static string host_id(const fs::path &file, Value account) {
    auto host = optional_file(file);
    while (host.ends_with('\n') || host.ends_with('\r')) host.pop_back();
    if (host.empty()) {
        host = account["ext_agent_host_id"].str();
        if (host.empty()) {
            auto r = random_id() + random_id();
            r[12] = '4';
            r[16] = "89ab"[r[16] % 4];
            host = "urn:uuid:" + r.substr(0, 8) + "-" + r.substr(8, 4) + "-" + r.substr(12, 4) +
                   "-" + r.substr(16, 4) + "-" + r.substr(20);
        }
        publish(file, host);
    }
    if (!host.starts_with("urn:uuid:") || host.size() != 45 ||
        host.find_first_not_of("abcdef0123456789-", 9) != string::npos)
        throw Error("invalid ChatGPT host ID");
    return host;
}

static string registration(const string &issuer, const string &client, const string &host,
                           const string &subject, const string &email) {
    return R"({"version":1,"issuer":)" + quote(issuer) + R"(,"client_id":)" + quote(client) +
           R"(,"ext_agent_host_id":)" + quote(host) + R"(,"subject":)" + quote(subject) +
           R"(,"email":)" + quote(email);
}
static void clear_tokens(const fs::path &file, Value data) {
    publish(file, registration(data["issuer"].str(), data["client_id"].str(),
                               data["ext_agent_host_id"].str(), data["subject"].str(),
                               data["email"].str()) +
                      "}");
}

// Refresh and initial exchange publish exactly one complete credential record.
static string exchange(const fs::path &file, const string &issuer, const string &host, Value prior,
                       const Grant &grant) {
    bool refresh = grant.nonce.empty();
    auto reply = auth_request(issuer + "/api/accounts/oauth/token",
                              grant.form + "&client_id=" + encode(grant.client) +
                                  "&resource=" + encode(openai_base));
    Doc tokens(reply.body);
    if (reply.status != 200) {
        if (refresh && tokens["error"].str() == "invalid_grant") clear_tokens(file, prior);
        throw Error("ChatGPT token exchange failed (HTTP " + to_string(reply.status) +
                    "). Run tny login.");
    }
    auto subject = prior["subject"].str(), email = prior["email"].str(),
         id = tokens["id_token"].str();
    if (!refresh || !id.empty()) {
        auto claims = identity(id, issuer, grant.client, grant.nonce);
        if (!subject.empty() && claims["sub"].str() != subject)
            throw Error("Different ChatGPT account. Use /login --new or tny login --new.");
        subject = claims["sub"].str();
        email = claims["email"].str(email);
    } else id = prior["id_token"].str();
    auto access = tokens["access_token"].str();
    auto renewal = tokens["refresh_token"].str(refresh ? prior["refresh_token"].str() : "");
    auto ttl = tokens["expires_in"].integer();
    auto type = tokens["token_type"].str("Bearer");
    if (access.empty() || renewal.empty() || (!refresh && !tokens["scope"].is_string()) || !ttl ||
        ttl > 31536000 || (type != "Bearer" && type != "bearer"))
        throw Error("invalid ChatGPT token response");
    string scopes;
    if (refresh && !tokens["scope"]) scopes = prior["scopes"].dump();
    else {
        std::istringstream in(tokens["scope"].str());
        string scope;
        while (in >> scope) append(scopes, quote(scope));
        scopes = "[" + scopes + "]";
    }
    string data = registration(issuer, grant.client, host, subject, email) +
                  R"(,"token_type":"Bearer","access_token":)" + quote(access) +
                  R"(,"refresh_token":)" + quote(renewal) + R"(,"id_token":)" + quote(id) +
                  R"(,"saved_at":)" + quote(stamp()) + R"(,"expires_in":)" + to_string(ttl) +
                  R"(,"expires_at":)" + quote(stamp(ttl)) + R"(,"scopes":)" + scopes;
    bool plan = granted(Doc(scopes));
    publish(file, data + R"(,"plan_usage":)" + (plan ? "true}" : "false}"));
    if (!plan) throw Error("ChatGPT plan access disabled. Run tny login to grant access.");
    return access;
}

void ChatGPT::login(string name, LoginMode mode, const std::function<bool()> &cancelled) const {
    if (!eligible()) throw Error("ChatGPT requires OpenAI Responses at " + endpoint);
    if (name.empty()) {
        auto active = selected();
        if (!fs::exists(record(active))) name = active;
        else if (mode == LoginMode::browser && isatty(STDIN_FILENO) && isatty(STDOUT_FILENO)) {
            std::cout << "Enter for a new ChatGPT account or workspace.\n"
                         "To reconnect, type a saved name (current: "
                      << active << ") > " << std::flush;
            if (!std::getline(std::cin, name) || cancelled()) throw Error("sign-in cancelled");
        }
        // Only a named reconnect should constrain the browser to a saved workspace.
        if (name.empty()) name = "--new";
    }
    // An issued client is scoped to one account and workspace. Never replace
    // it just because a different account was chosen in the browser.
    bool fresh = name == "+" || name == "--new";
    if (fresh) {
        size_t n = 1;
        do name = "account-" + to_string(n++);
        while (fs::exists(record(name)));
    }
    auto file = record(name);
    fs::create_directories(file.parent_path());
    auto prior = load(file, issuer);
    if (fresh && prior["client_id"]) throw Error("ChatGPT account added during login. Try again.");
    string host;
    {
        Lock lock;
        lock.acquire(state / "openai-auth.lock", true);
        host = host_id(state / "openai-host-id", prior);
    }
    if (mode == LoginMode::browser && endpoint != openai_base) mode = LoginMode::no_browser;
    auto grant = authorize(issuer, host, prior, mode, cancelled);
    if (!grant) return login("--new", mode, cancelled);
    Lock lock;
    lock.acquire(state / "openai-auth.lock", true);
    if (load(file, issuer).dump() != prior.dump())
        throw Error("ChatGPT credentials changed during login. Try again.");
    exchange(file, issuer, host, prior, *grant);
    publish(state / "openai-account", name);
}

void ChatGPT::logout(bool forget) const {
    auto file = record(selected());
    if (!fs::exists(file)) return;
    Lock lock;
    lock.acquire(state / "openai-auth.lock", true);
    auto data = load(file, issuer);
    if (!data["client_id"]) return;
    auto token = data["refresh_token"].str();
    bool revoked = token.empty();
    for (int i = 0; !revoked && i < 2; ++i) {
        if (i) sleep(1);
        try {
            auto result = auth_request(issuer + "/api/accounts/oauth/revoke",
                                       "token_type_hint=refresh_token&token=" + encode(token) +
                                           "&client_id=" + encode(data["client_id"].str()));
            revoked = result.status == 200;
            if (result.status < 500) break;
        } catch (const Error &) {}
    }
    if (forget) fs::remove(file);
    else clear_tokens(file, data);
    if (!revoked)
        throw Error(
            "Signed out locally. Revocation unconfirmed. Disconnect tny in ChatGPT settings.");
}

std::function<string()> ChatGPT::credentials() const {
    if (!cfg.key.empty()) return {};
    if (!eligible())
        throw Error("set an API key for this endpoint. ChatGPT requires OpenAI Responses.");
    auto file = record(selected());
    auto data = load(file, issuer);
    if (data["access_token"].str().empty()) throw Error("run tny login or set OPENAI_API_KEY");
    // Pin the registration for this turn, including after logout and re-registration.
    return [file, issuer = issuer, state = state, client = data["client_id"].str()]() {
        Lock lock;
        lock.acquire(state / "openai-auth.lock", true);
        auto data = load(file, issuer);
        auto token = data["access_token"].str();
        if (token.empty() || data["client_id"].str() != client)
            throw Error("ChatGPT login changed. Start a new turn.");
        if (!granted(data["scopes"])) throw Error("run tny login to grant ChatGPT plan access");
        if (data["expires_at"].str() > stamp(180)) return token;
        auto ref = data["refresh_token"].str();
        if (ref.empty()) throw Error("ChatGPT session expiring. Run tny login.");
        Grant grant{
            data["client_id"].str(), {}, "grant_type=refresh_token&refresh_token=" + encode(ref)};
        return exchange(file, issuer, data["ext_agent_host_id"].str(), data, grant);
    };
}
} // namespace tny
