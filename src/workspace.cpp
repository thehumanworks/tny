#include "workspace.hpp"
#include <arpa/inet.h>

namespace tny {
string Remote::target() const {
    string s = host;
    if (s.find(':') != string::npos) {
        s.insert(s.find('@') + 1, "[");
        s += ']';
    }
    if (!port.empty()) s += ":" + port;
    return s;
}
string Config::workspace() const {
    return remote ? "ssh://" + remote.target() + remote.path : cwd.string();
}

// OpenSSH passes one string to the remote login shell. Only the remote sh
// interprets the script. The destination and port are separate argv entries.
static string literal(string_view text) {
    string out = "'";
    for (char c : text)
        if (c == '\'') out += "'\\''";
        else out += c;
    return out + "'";
}

Job::Job(const Config &cfg, const string &script, int timeout, size_t limit, bool quiet) {
    const auto &r = cfg.remote;
    if (!r) {
        const char *args[] = {TNY_SHELL, "-c", script.c_str(), nullptr};
        child = launch(cfg.cwd.c_str(), args, timeout, limit, quiet);
        return;
    }
    string line;
    if (!r.path.empty()) line = "cd " + literal(r.path) + " || exit 1\n";
    line = "exec sh -c " + literal(line + script);
    const char *args[] = {"ssh",   "-T",    "-oBatchMode=yes", "-oConnectTimeout=15",
                          nullptr, nullptr, nullptr,           nullptr,
                          nullptr, nullptr};
    int n = 4;
    if (!r.port.empty()) {
        args[n++] = "-p";
        args[n++] = r.port.c_str();
    }
    args[n++] = "--";
    args[n++] = r.host.c_str();
    args[n] = line.c_str();
    child = launch(".", args, timeout, limit, quiet);
}
void Job::wait(const IO &io) {
    while (child.pid > 0) {
        if (io.cancelled()) interrupt_process(&child);
        else advance(&child, 100);
    }
}
string Job::text(const IO &io) {
    wait(io);
    if (child.problem) throw Error(child.problem);
    if (child.status)
        throw Error("SSH workspace unavailable (exit " + to_string(child.status) + ")");
    if (text_prefix(child.data, child.size) != child.size) throw Error("invalid workspace text");
    return string(output());
}

Remote connect_remote(string target, const string &dir, const IO &io) {
    if (target.starts_with("ssh://")) target.erase(0, 6);
    constexpr auto valid = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-.";
    auto at = target.find('@');
    if (at != string::npos && (!at || target[0] == '-' || target.find_first_not_of(valid) != at))
        throw Error("expected [user@]host[:port], authenticate via OpenSSH");
    auto start = at + 1;
    if (start >= target.size()) throw Error("missing SSH host");
    auto end = target.find(']', start);
    bool ipv6 = target[start] == '[';
    if (ipv6 && end == string::npos) throw Error("expected [IPv6]:port");
    auto colon = ipv6 ? end + 1 : target.find(':', start);
    Config probe;
    auto &r = probe.remote;
    if (colon < target.size()) {
        if (target[colon] != ':') throw Error("invalid SSH target");
        auto port = number(string_view(target).substr(colon + 1));
        if (!port || port > 65535) throw Error("expected SSH port 1..65535");
        r.port = to_string(port);
        target.resize(colon);
    }
    if (ipv6) {
        in6_addr addr;
        target.pop_back();
        target.erase(start, 1);
        if (inet_pton(AF_INET6, target.c_str() + start, &addr) != 1)
            throw Error("invalid IPv6 address");
    } else if (start == target.size() || target[start] == '-' ||
               target.find_first_not_of(valid, start) != string::npos)
        throw Error("invalid SSH target");
    r.host = target;
    if (dir.find_first_of("\r\n") != string::npos) throw Error("invalid SSH directory");
    string path = dir.empty() ? "." : dir;
    if (path.starts_with('-')) path = "./" + path;
    path = path == "~" || path.starts_with("~/") ? "\"$HOME\"" + literal(path.substr(1))
                                                 : literal(path);
    Job resolve(probe, "unset CDPATH; cd " + path + " && pwd -P", 30, 8192, true);
    r.path = resolve.text(io);
    if (r.path.size() < 2 || r.path.front() != '/' ||
        r.path.find_first_of("\r\n") != r.path.size() - 1)
        throw Error("cannot resolve remote directory");
    r.path.pop_back();
    return r;
}
} // namespace tny
