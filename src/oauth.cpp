#include "oauth.hpp"
#include <algorithm>
#include <chrono>
#include <ctime>
#include <iostream>
#include <fcntl.h>
#include <netinet/in.h>
#include <sys/socket.h>
#include <openssl/core_names.h>
#include <openssl/evp.h>
#include <openssl/param_build.h>
#include <openssl/sha.h>
#include <poll.h>
#include <spawn.h>
#include <sys/wait.h>
#include <termios.h>
#include <unistd.h>

extern char **environ;

namespace tny {
string encode(string_view value) {
    string result;
    constexpr char hex[] = "0123456789ABCDEF";
    for (unsigned char c : value) {
        if (isalnum(c) || c == '-' || c == '.' || c == '_' || c == '~') result += char(c);
        else {
            result += '%';
            result += hex[c >> 4];
            result += hex[c & 15];
        }
    }
    return result;
}

static string decode(string_view s) {
    string value;
    for (size_t i = 0; i < s.size(); ++i) {
        char c = s[i];
        if (c == '%') {
            if (i + 2 >= s.size()) throw Error("short escape");
            unsigned n;
            auto *p = s.data() + i + 1;
            auto [end, ec] = std::from_chars(p, p + 2, n, 16);
            if (end != p + 2 || ec != std::errc{}) throw Error("bad escape");
            c = char(n);
            i += 2;
        } else if (c == '+') c = ' ';
        if ((unsigned char)c < 32) throw Error("invalid query");
        value += c;
    }
    return value;
}

static string challenge(const string &verifier) {
    unsigned char digest[SHA256_DIGEST_LENGTH], buf[45];
    SHA256((const unsigned char *)verifier.data(), verifier.size(), digest);
    EVP_EncodeBlock(buf, digest, sizeof digest);
    string result((char *)buf, 43);
    std::replace(result.begin(), result.end(), '+', '-');
    std::replace(result.begin(), result.end(), '/', '_');
    return result;
}

struct Socket {
    int fd;
    ~Socket() {
        if (fd >= 0) close(fd);
    }
};
using Clock = std::chrono::steady_clock;
static int ready(int fd, Clock::time_point until, const std::function<bool()> &cancelled,
                 int input = -1) {
    pollfd fds[] = {{fd, POLLIN, 0}, {input, POLLIN, 0}};
    while (Clock::now() < until) {
        if (cancelled()) throw Error("sign-in cancelled");
        int n = poll(fds, 2, 200);
        if (n > 0) {
            if (fds[1].revents) return input;
            return fds[0].revents & POLLIN ? fd : -1;
        }
        if (n < 0 && errno != EINTR) throw Error("sign-in listener failed");
    }
    return -1;
}

// The redirect contains a one-use code. Hide it before showing the link and
// restore the terminal on every exit, including cancellation and timeout.
struct HiddenInput {
    termios saved{};
    bool tty = isatty(STDIN_FILENO);
    HiddenInput() {
        if (!tty) return;
        if (tcgetattr(STDIN_FILENO, &saved)) throw Error("cannot read terminal settings");
        auto hidden = saved;
        hidden.c_lflag &= ~(ECHO | ECHONL);
        if (tcsetattr(STDIN_FILENO, TCSANOW, &hidden)) throw Error("cannot hide sign-in input");
    }
    ~HiddenInput() {
        if (tty)
            while (tcsetattr(STDIN_FILENO, TCSAFLUSH, &saved) && errno == EINTR) {}
    }
};

using Params = std::map<string, string>;
static Params parse_callback(string_view url, string_view expected) {
    auto sep = url.find('?');
    if (sep == string_view::npos || url.substr(0, sep) != expected ||
        url.find_first_of(" \t\r\n#") != string_view::npos)
        return {};
    auto q = url.substr(sep + 1);
    Params params;
    try {
        while (!q.empty()) {
            auto next = q.find('&');
            auto pair = q.substr(0, next);
            auto pos = pair.find('=');
            if (pos == string::npos ||
                !params.emplace(decode(pair.substr(0, pos)), decode(pair.substr(pos + 1))).second)
                return {};
            if (next == string::npos) break;
            q.remove_prefix(next + 1);
        }
    } catch (const Error &) { return {}; }
    return params;
}

static Params callback(int fd, const std::function<bool()> &cancelled) {
    auto until = Clock::now() + std::chrono::seconds(3);
    string request;
    while (request.find("\r\n\r\n") == string::npos) {
        if (request.size() >= 16384 || ready(fd, until, cancelled) < 0) return {};
        char buf[2048];
        auto n = read(fd, buf, sizeof buf);
        if (n <= 0) return {};
        request.append(buf, n);
    }
    string_view q(request);
    if (!q.starts_with("GET ")) return {};
    q.remove_prefix(4);
    auto end = q.find(' ');
    if (end >= q.find('\r')) return {};
    return parse_callback(q.substr(0, end), "/auth/callback");
}

static Params wait_callback(int listener, int input, const string &uri, const string &state,
                            const std::function<bool()> &cancelled, bool reconnect) {
    auto matches = [&](Params &p) {
        return p["state"] == state &&
               (!p["code"].empty() || p.contains("error") || p.contains("error_code"));
    };
    auto until = Clock::now() + std::chrono::minutes(10);
    string line;
    for (;;) {
        int fd = ready(listener, until, cancelled, input);
        if (fd < 0) throw Error("ChatGPT sign-in timed out");
        if (fd == input) {
            char buf[2048];
            auto n = read(input, buf, sizeof buf);
            if (n < 0 && errno == EINTR) continue;
            if (n <= 0) throw Error("sign-in cancelled");
            for (char c : string_view(buf, n)) {
                if (c != '\n') {
                    if (line.size() >= 16384) throw Error("callback URL too long");
                    line += c;
                    continue;
                }
                auto first = line.find_first_not_of(" \t\r");
                if (first == string::npos) {
                    line.clear();
                    continue;
                }
                auto last = line.find_last_not_of(" \t\r");
                auto text = string_view(line).substr(first, last - first + 1);
                // OpenAI may show the denial in the browser without redirecting.
                if (reconnect && text == "+") return {};
                auto p = parse_callback(text, uri);
                if (matches(p)) return p;
                line.clear();
                std::cout << "Invalid callback. Paste the full callback URL from this login and "
                             "press Enter.\n"
                          << std::flush;
            }
            continue;
        }
        Socket peer{accept(listener, nullptr, nullptr)};
        if (peer.fd < 0) continue;
        auto p = callback(peer.fd, cancelled);
        bool valid = matches(p);
        string reply = valid ? "HTTP/1.1 200 OK" : "HTTP/1.1 400 Bad Request";
        reply +=
            "\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n";
        reply += valid ? "Return to tny to check sign-in."
                       : "Invalid callback. Return to the sign-in page.";
        (void)send(peer.fd, reply.data(), reply.size(), 0);
        if (valid) return p;
    }
}

// Service the callback even when a browser launcher waits for the page to load.
struct Browser {
    pid_t pid = -1;
    ~Browser() {
        if (pid > 0) waitpid(pid, nullptr, WNOHANG);
    }
    void open(string url) {
#ifdef __APPLE__
        char app[] = "open";
#else
        char app[] = "xdg-open";
#endif
        char *args[] = {app, url.data(), nullptr};
        if (posix_spawnp(&pid, app, nullptr, nullptr, args, environ)) pid = -1;
    }
};

std::optional<Grant> authorize(const string &issuer, const string &host, Value account,
                               LoginMode mode, const std::function<bool()> &cancelled) {
    Socket listener{socket(AF_INET, SOCK_STREAM, 0)};
    if (listener.fd < 0) throw Error("cannot create sign-in socket");
    sockaddr_in addr{};
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = htons(1455);
    socklen_t len = sizeof addr;
    auto *sa = reinterpret_cast<sockaddr *>(&addr);
    if (bind(listener.fd, sa, len)) {
        addr.sin_port = 0;
        if (bind(listener.fd, sa, len)) throw Error("cannot bind sign-in callback");
    }
    if (fcntl(listener.fd, F_SETFD, FD_CLOEXEC) || listen(listener.fd, 4) ||
        getsockname(listener.fd, sa, &len))
        throw Error("cannot listen for sign-in");
    string uri = "http://127.0.0.1:" + to_string(ntohs(addr.sin_port)) + "/auth/callback";
    string state = random_id() + random_id(), nonce = random_id() + random_id(),
           verifier = random_id() + random_id() + random_id() + random_id();
    string client = account["client_id"].str();
    string url = issuer + "/api/accounts/authorize?response_type=code&client_id=";
    url += client.empty() ? "dynamic_agent_client&agent_name_hint=tny" : encode(client);
    // Let the system browser offer account selection and passkeys. Neither an
    // old email nor an ID token belongs in a URL we also print to the terminal.
    if (!client.empty() && yyjson_is_false(account["plan_usage"].v)) url += "&prompt=consent";
    url += "&ext_agent_host_id=" + encode(host) + "&redirect_uri=" + encode(uri) + "&scope=" +
           encode("openid profile email offline_access resource.invoke chatgpt.tokens.use.direct") +
           "&resource=" + encode(openai_base) + "&state=" + state + "&nonce=" + nonce +
           "&code_challenge_method=S256&code_challenge=" + challenge(verifier);
    if (listener.fd == STDIN_FILENO && mode == LoginMode::device)
        throw Error("device login needs standard input");
    HiddenInput hidden;
    int input = hidden.tty || mode == LoginMode::device ? STDIN_FILENO : -1;
    std::cout << "Continue with ChatGPT\n"
                 "Choose your account in the browser. For a passkey, enter its email there.\n"
              << url << "\n";
    if (input >= 0)
        std::cout << "On another device, copy the final 127.0.0.1 address even if the page fails "
                     "to load.\n"
                     "Paste the full callback URL here and press Enter."
                  << (hidden.tty ? " Input is hidden.\n" : "\n");
    if (!client.empty() && input >= 0)
        std::cout << "Workspace denied in the browser? Type + here and press Enter "
                     "to choose a new account or workspace.\n";
    std::cout << std::flush;
    Browser opener;
    if (mode == LoginMode::browser) opener.open(url);
    auto p = wait_callback(listener.fd, input, uri, state, cancelled, !client.empty());
    if (p.empty()) return std::nullopt;
    if (p.contains("error") || p.contains("error_code")) {
        constexpr auto denied = "3p_login_workspace_scope_denied";
        if (p["error"] != denied && p["error_code"] != denied)
            throw Error("ChatGPT authorization denied");
        throw Error(string("ChatGPT denied workspace access (") + denied + "). " +
                    (client.empty()
                         ? "Choose an eligible workspace or check with its admin."
                         : "Choose a new workspace with /login --new or tny login --new."));
    }
    if (client.empty()) client = p["client_id"];
    if (client.empty() || client == "dynamic_agent_client" ||
        (p.contains("client_id") && p["client_id"] != client) || p["code"].empty())
        throw Error("incomplete or mismatched ChatGPT authorization");
    return Grant{client, nonce,
                 "grant_type=authorization_code&code=" + encode(p["code"]) +
                     "&code_verifier=" + verifier + "&redirect_uri=" + encode(uri)};
}

static string unbase64(string s) {
    if (s.empty() || s.size() % 4 == 1 ||
        s.find_first_not_of("0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ-_") !=
            string::npos)
        throw Error("invalid base64url");
    std::replace(s.begin(), s.end(), '-', '+');
    std::replace(s.begin(), s.end(), '_', '/');
    size_t len = s.size() * 6 / 8;
    while (s.size() % 4) s += '=';
    string bytes(s.size(), '\0');
    if (EVP_DecodeBlock((unsigned char *)bytes.data(), (const unsigned char *)s.data(), s.size()) <
        0)
        throw Error("invalid base64url");
    bytes.resize(len);
    return bytes;
}

template <auto Free, typename T> static auto owned(T *p) {
    if (!p) throw Error("cannot load signing key");
    return std::unique_ptr<T, decltype(Free)>(p, Free);
}
static auto integer(string bytes) {
    return owned<BN_free>(BN_bin2bn((const unsigned char *)bytes.data(), bytes.size(), nullptr));
}
static bool verified(Value jwk, string_view data, const string &sig) {
    auto n = integer(unbase64(jwk["n"].str())), e = integer(unbase64(jwk["e"].str()));
    auto b = owned<OSSL_PARAM_BLD_free>(OSSL_PARAM_BLD_new());
    if (BN_num_bits(n.get()) < 2048 ||
        !OSSL_PARAM_BLD_push_BN(b.get(), OSSL_PKEY_PARAM_RSA_N, n.get()) ||
        !OSSL_PARAM_BLD_push_BN(b.get(), OSSL_PKEY_PARAM_RSA_E, e.get()))
        return false;
    auto params = owned<OSSL_PARAM_free>(OSSL_PARAM_BLD_to_param(b.get()));
    auto ctx = owned<EVP_PKEY_CTX_free>(EVP_PKEY_CTX_new_from_name(nullptr, "RSA", nullptr));
    EVP_PKEY *key = nullptr;
    if (EVP_PKEY_fromdata_init(ctx.get()) <= 0 ||
        EVP_PKEY_fromdata(ctx.get(), &key, EVP_PKEY_PUBLIC_KEY, params.get()) <= 0)
        return false;
    auto pub = owned<EVP_PKEY_free>(key);
    auto md = owned<EVP_MD_CTX_free>(EVP_MD_CTX_new());
    return EVP_DigestVerifyInit(md.get(), nullptr, EVP_sha256(), nullptr, pub.get()) == 1 &&
           EVP_DigestVerify(md.get(), (const unsigned char *)sig.data(), sig.size(),
                            (const unsigned char *)data.data(), data.size()) == 1;
}

Doc identity(const string &token, const string &issuer, const string &client, const string &nonce) {
    auto a = token.find('.'), b = token.rfind('.');
    if (a == b) throw Error("missing or malformed ID token");
    Doc header(unbase64(token.substr(0, a)));
    auto kid = header["kid"].str();
    if (header["alg"].str() != "RS256" || kid.empty()) throw Error("unsupported ID token");
    auto keys = auth_request(issuer + "/.well-known/jwks.json");
    if (keys.status != 200) throw Error("cannot fetch OpenAI signing keys");
    Doc jwks(keys.body);
    auto list = jwks["keys"];
    for (size_t i = 0; i < list.count(); i++) {
        auto key = list.at(i);
        if (key["kid"].str() != kid || key["kty"].str() != "RSA" ||
            key["use"].str("sig") != "sig" || key["alg"].str("RS256") != "RS256")
            continue;
        if (!verified(key, string_view(token).substr(0, b), unbase64(token.substr(b + 1)))) break;
        Doc claims(unbase64(token.substr(a + 1, b - a - 1)));
        auto aud = claims["aud"];
        bool match = aud.str() == client;
        for (size_t j = 0; j < aud.count(); ++j) match |= aud.at(j).str() == client;
        if (!match || claims["iss"].str() != issuer ||
            claims["exp"].integer() <= size_t(time(nullptr)) ||
            (!nonce.empty() && claims["nonce"].str() != nonce) || claims["sub"].str().empty())
            throw Error("invalid ChatGPT identity");
        return claims;
    }
    throw Error("invalid ChatGPT ID token signature");
}
} // namespace tny
