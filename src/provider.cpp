#include "stream.hpp"
#include <dlfcn.h>

namespace tny {
static constexpr auto tool =
    R"("name":"terminal","description":"Run a shell command in the workspace. Default timeout 120 seconds.","parameters":{"type":"object","properties":{"command":{"type":"string"},"timeout_s":{"type":"integer","minimum":1,"maximum":86400}},"required":["command"],"additionalProperties":false},"strict":false)";

// Local commands have no dependency on a TLS stack at startup. Resolve the
// system libcurl ABI once, leaving its connection cache scoped to one turn.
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
Provider::Provider(const Config &c) : cfg(c), system(instructions(c)) {
    if (cfg.key.find_first_of("\r\n") != string::npos) throw Error("invalid API key");
    curl = http().init();
    if (!curl) throw Error("curl initialization failed");
}
Provider::~Provider() { http().cleanup(curl); }

Message Provider::next(const Session &s, Usage &usage, IO &io) {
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
    body += "]}";
    string url = cfg.base + (cfg.chat ? "/chat/completions" : "/responses");
    Stream stream(io, usage, cfg.chat);
    http().reset(curl);
    auto set = [&](CURLoption option, auto value) {
        if (http().setopt(curl, option, value) != CURLE_OK) throw Error("cannot set HTTP option");
    };
    set(CURLOPT_URL, url.c_str());
    set(CURLOPT_PROTOCOLS_STR, "http,https");
    set(CURLOPT_NOSIGNAL, 1L);
    set(CURLOPT_CONNECTTIMEOUT, 15L);
    set(CURLOPT_LOW_SPEED_TIME, 180L);
    set(CURLOPT_LOW_SPEED_LIMIT, 1L);
    set(CURLOPT_WRITEFUNCTION, Stream::receive);
    set(CURLOPT_WRITEDATA, &stream);
    set(CURLOPT_NOPROGRESS, 0L);
    set(CURLOPT_XFERINFOFUNCTION, Stream::progress);
    set(CURLOPT_XFERINFODATA, &io);
    set(CURLOPT_POSTFIELDS, body.c_str());
    set(CURLOPT_POSTFIELDSIZE_LARGE, curl_off_t(body.size()));
    string auth = "Authorization: Bearer " + cfg.key;
    curl_slist bearer{auth.data(), nullptr};
    char json[] = "Content-Type: application/json", no_continue[] = "Expect:";
    curl_slist headers{json, &bearer}, first{no_continue, &headers};
    set(CURLOPT_HTTPHEADER, &first);
    ++usage.requests;
    auto code = http().perform(curl);
    long status = 0;
    http().getinfo(curl, CURLINFO_RESPONSE_CODE, &status);
    if (status && status != 200) {
        string why;
        try {
            why = Doc(stream.pending)["error"]["message"].str();
        } catch (const Error &) {}
        throw Error("HTTP " + to_string(status) + " " + prefix(why, 500));
    }
    if (stream.error) std::rethrow_exception(stream.error);
    if (code != CURLE_OK) throw Error(http().strerror(code));
    auto reply = stream.finish();
    if (cfg.embedded && !reply.calls.empty()) throw Error("unexpected tool call");
    return reply;
}
} // namespace tny
