#include "stream.hpp"
#include "signin.hpp"
#include <algorithm>
#include <dlfcn.h>

namespace tny {
static constexpr auto tool =
    R"("name":"terminal","description":"Run a shell command in the workspace. Default timeout 120 seconds.","parameters":{"type":"object","properties":{"command":{"type":"string"},"timeout_s":{"type":"integer","minimum":1,"maximum":86400}},"required":["command"],"additionalProperties":false},"strict":false)";

// Resolve libcurl on the first network request. Keep its connection cache scoped to one turn.
struct Http {
    void *lib = dlopen(TNY_CURL, RTLD_LAZY | RTLD_LOCAL);
    template <typename T> T symbol(const char *name) {
        auto addr = lib ? dlsym(lib, name) : nullptr;
        if (!addr) throw Error("libcurl unavailable: " + string(dlerror()));
        return reinterpret_cast<T>(addr);
    }
    decltype(&curl_easy_init) init = symbol<decltype(init)>("curl_easy_init");
    decltype(&curl_easy_cleanup) cleanup = symbol<decltype(cleanup)>("curl_easy_cleanup");
    decltype(&curl_easy_reset) reset = symbol<decltype(reset)>("curl_easy_reset");
    decltype(&curl_easy_setopt) setopt = symbol<decltype(setopt)>("curl_easy_setopt");
    decltype(&curl_easy_perform) perform = symbol<decltype(perform)>("curl_easy_perform");
    decltype(&curl_easy_getinfo) getinfo = symbol<decltype(getinfo)>("curl_easy_getinfo");
    decltype(&curl_easy_strerror) strerror = symbol<decltype(strerror)>("curl_easy_strerror");
};
static const Http &http() {
    static const Http api;
    return api;
}
static void option(CURL *curl, CURLoption key, auto value) {
    if (http().setopt(curl, key, value) != CURLE_OK) throw Error("cannot set HTTP option");
}

static void prepare(CURL *curl, const string &url) {
    option(curl, CURLOPT_URL, url.c_str());
    option(curl, CURLOPT_PROTOCOLS_STR, "http,https");
    option(curl, CURLOPT_NOSIGNAL, 1L);
    option(curl, CURLOPT_CONNECTTIMEOUT, 15L);
}

// A separate handle keeps issuer requests free of inference headers and
// disables redirects. Never include a token endpoint body in diagnostics.
static size_t collect(char *data, size_t size, size_t n, void *out) noexcept {
    auto &body = *static_cast<string *>(out);
    if (size * n > 1024 * 1024 - body.size()) return 0;
    try {
        body.append(data, size * n);
        return size * n;
    } catch (...) { return 0; }
}

AuthResponse auth_request(const string &url, const string &form) {
    std::unique_ptr<CURL, decltype(&curl_easy_cleanup)> handle(http().init(), http().cleanup);
    if (!handle) throw Error("curl initialization failed");
    CURL *curl = handle.get();
    AuthResponse result;
    prepare(curl, url);
    option(curl, CURLOPT_TIMEOUT, 30L);
    option(curl, CURLOPT_WRITEFUNCTION, collect);
    option(curl, CURLOPT_WRITEDATA, &result.body);
    if (!form.empty()) option(curl, CURLOPT_POSTFIELDS, form.c_str());
    auto code = http().perform(curl);
    if (code != CURLE_OK) throw Error(http().strerror(code));
    http().getinfo(curl, CURLINFO_RESPONSE_CODE, &result.status);
    return result;
}
Provider::Provider(const Config &c, const IO &io) : cfg(c), system(instructions(c, io)) {
    curl = http().init();
    if (!curl) throw Error("curl initialization failed");
}
Provider::~Provider() { http().cleanup(curl); }

Message Provider::next(Session &s, Usage &usage, IO &io) {
    if (!sent) {
        if (cfg.chat) append(input, Message("system", system).json());
        if (!s.view.note.empty()) append(input, Message("assistant", s.view.note).json());
    }
    for (; sent < s.messages.size(); ++sent)
        if (s.view.active(sent)) append(input, s.messages[sent].wire(cfg.chat));
    string body = R"({"stream":true,"model":)" + quote(cfg.model);
    if (!cfg.embedded) {
        body += R"(,"tools":[{"type":"function",)";
        if (cfg.chat) body += R"("function":{)";
        body += tool;
        if (cfg.chat) body += '}';
        body += "}]";
    }
    if (cfg.chat) {
        body += R"(,"stream_options":{"include_usage":true})";
        if (!cfg.effort.empty()) body += R"(,"reasoning_effort":)" + quote(cfg.effort);
        body += R"(,"messages":[)";
    } else {
        body += R"(,"store":false,"instructions":)" + quote(system);
        if (!cfg.effort.empty()) body += R"(,"reasoning":{"effort":)" + quote(cfg.effort) + "}";
        body += R"(,"input":[)";
    }
    body += input;
    // The previous input count includes cached tokens. Estimate only the
    // bytes added since then, or the entire active request on a fresh view.
    size_t bytes = body.size(), estimate = bytes / 3;
    if (s.meter.bytes && bytes >= s.meter.bytes) {
        size_t added = (bytes - s.meter.bytes) / 3;
        estimate = std::min(s.meter.tokens, SIZE_MAX - added) + added;
    }
    if (!cfg.embedded) {
        auto percent = cfg.percent(estimate);
        string hint = "tny context ~" + to_string(percent) + "% used (~" + to_string(estimate) +
                      "/" + to_string(cfg.window) + " tokens). ";
        if (percent >= 85)
            hint += "If more work remains, make room with tny context compact 'HANDOVER' alone. "
                    "Summarize the goal, constraints, progress and next steps. Keep indices if "
                    "useful. Clear discards the handover.";
        else hint += "Plan a handover at 85%.";
        // Keep changing telemetry out of the cached prefix and the transcript.
        body += "," + Message(cfg.chat ? "system" : "developer", hint).json();
    }
    body += "]}";
    string url = cfg.base + (cfg.chat ? "/chat/completions" : "/responses");
    Stream stream(io, usage, cfg.chat);
    http().reset(curl);
    prepare(curl, url);
    option(curl, CURLOPT_LOW_SPEED_TIME, 180L);
    option(curl, CURLOPT_LOW_SPEED_LIMIT, 1L);
    option(curl, CURLOPT_WRITEFUNCTION, Stream::receive);
    option(curl, CURLOPT_WRITEDATA, &stream);
    option(curl, CURLOPT_NOPROGRESS, 0L);
    option(curl, CURLOPT_XFERINFOFUNCTION, Stream::progress);
    option(curl, CURLOPT_XFERINFODATA, &io);
    option(curl, CURLOPT_POSTFIELDS, body.c_str());
    option(curl, CURLOPT_POSTFIELDSIZE_LARGE, curl_off_t(body.size()));
    string auth = "Authorization: Bearer " + (io.access_token ? io.access_token() : cfg.key);
    if (auth.find_first_of("\r\n") != string::npos) throw Error("invalid credential");
    curl_slist bearer{auth.data(), nullptr};
    char json[] = "Content-Type: application/json", no_continue[] = "Expect:";
    curl_slist headers{json, &bearer}, first{no_continue, &headers};
    option(curl, CURLOPT_HTTPHEADER, &first);
    size_t prior = usage.input;
    ++usage.requests;
    auto code = http().perform(curl);
    long status = 0;
    http().getinfo(curl, CURLINFO_RESPONSE_CODE, &status);
    if (status && status != 200) {
        if (io.access_token && (status == 401 || status == 403))
            throw Error("ChatGPT access denied. Check plan access or run tny login again.");
        string why;
        try {
            why = Doc(stream.pending)["error"]["message"].str();
        } catch (const Error &) {}
        throw Error("HTTP " + to_string(status) + " " + prefix(why, 500));
    }
    if (stream.error) std::rethrow_exception(stream.error);
    if (code != CURLE_OK) throw Error(http().strerror(code));
    auto reply = stream.finish();
    s.last_input = usage.input - prior;
    s.meter = {s.last_input ? s.last_input : estimate, bytes};
    if (cfg.embedded && !reply.calls.empty()) throw Error("unexpected tool call");
    return reply;
}
} // namespace tny
