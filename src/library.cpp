// C clients have an explicit, inference-only contract. No CLI, environment
// discovery, shell access or extension callbacks are enabled by linking libtny.
#include "tny/tny.h"
#include "tny.hpp"
#include "host.h"
#include <algorithm>
#include <atomic>
#include <condition_variable>
#include <deque>
#include <fstream>
#include <thread>
#include <unistd.h>

using namespace tny;
using namespace std::chrono;
struct tny_error {
    int code;
    string message;
};
struct tny_runtime {
    Config cfg;
    std::thread::id owner = std::this_thread::get_id();
    pid_t pid = getpid();
    tny_session *session = nullptr;
    bool owns() const { return pid == getpid() && owner == std::this_thread::get_id(); }
};
struct tny_event {
    tny_event_view_v0 view{};
    string text, id, turn;
};

static tny_bytes bytes(string_view s) { return {s.data(), s.size()}; }
static string copy(tny_bytes s, size_t max = 1024 * 1024) {
    if (!s.len) return {};
    if (!s.ptr || s.len > max || text_prefix(s.ptr, s.len) != s.len)
        throw TNY_STATUS_INVALID_ARGUMENT;
    return {s.ptr, size_t(s.len)};
}
static int failure(tny_error **e, int code, const char *message) noexcept {
    if (e) try {
            *e = new tny_error{code, message};
        } catch (...) { *e = nullptr; }
    return code;
}
template <class Fn> static int guard(tny_error **e, Fn fn) noexcept {
    if (e) *e = nullptr;
    try {
        return fn();
    } catch (int code) {
        return failure(e, code, "invalid or unsupported option");
    } catch (const std::bad_alloc &) { return TNY_STATUS_OOM; } catch (const std::exception &x) {
        return failure(e, TNY_STATUS_IO, x.what());
    } catch (...) { return TNY_STATUS_INTERNAL; }
}
uint32_t tny_abi_version() { return TNY_ABI_VERSION; }
tny_bytes tny_library_version() { return bytes(TNY_VERSION); }
int32_t tny_error_code(const tny_error *e) { return e ? e->code : 0; }
tny_bytes tny_error_message(const tny_error *e) { return e ? bytes(e->message) : tny_bytes{}; }
void tny_error_free(tny_error *e) { delete e; }

// Validate both sizes before reading a caller's potentially short ABI record.
// The frozen initializers are the single source of legal field boundaries.
template <class T, class Init> static T record(const T *p, uint64_t capacity, Init init) {
    T v{};
    if (!p || init(&v, capacity) || p->struct_size > capacity || init(&v, p->struct_size))
        throw TNY_STATUS_INVALID_ARGUMENT;
    memcpy(&v, p, std::min(sizeof v, size_t(p->struct_size)));
    if constexpr (requires { v.abi_version; })
        if (v.abi_version != 1) throw TNY_STATUS_UNSUPPORTED;
    return v;
}
static string token(tny_bytes field, size_t max) {
    string s = copy(field, max);
    if (s.find_first_not_of("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.-") !=
        string::npos)
        throw TNY_STATUS_INVALID_ARGUMENT;
    return s;
}
static void apply(Config &c, const tny_runtime_options_v0 &v) {
    auto o = record(&v, sizeof v, tny_runtime_options_init);
    c.embedded = true;
    string name = copy(o.provider);
    if (!name.empty() && name != "openai") throw TNY_STATUS_UNSUPPORTED;
    string wire = copy(o.wire_api);
    if (!wire.empty() && wire != "chat" && wire != "responses") throw TNY_STATUS_INVALID_ARGUMENT;
    if (o.permission_mode > TNY_PERMISSION_YOLO || o.persistence > 1 || o.max_steps > INT32_MAX)
        throw TNY_STATUS_INVALID_ARGUMENT;
    c.chat = wire == "chat";
    c.save = o.persistence;
    c.cwd = copy(o.workspace);
    if (c.cwd.empty() || !fs::is_directory(c.cwd)) throw TNY_STATUS_INVALID_ARGUMENT;
    c.cwd = fs::canonical(c.cwd);
    c.state = copy(o.state_dir);
    if (c.save && !c.state.is_absolute()) throw TNY_STATUS_INVALID_ARGUMENT;
    c.steps = o.max_steps;
    c.key = copy(o.api_key);
    c.model = copy(o.model);
    c.base = copy(o.base_url);
    if (c.model.empty()) c.model = default_openai_model;
    if (c.base.empty()) c.base = "https://api.openai.com/v1";
    while (c.base.ends_with('/')) c.base.pop_back();
    if (!c.base.starts_with("http://") && !c.base.starts_with("https://"))
        throw TNY_STATUS_INVALID_ARGUMENT;
}
static void apply(Config &c, const tny_runtime_options_v1 &v) {
    auto o = record(&v, sizeof v, tny_runtime_options_v1_init);
    if (o.host_services) throw TNY_STATUS_UNSUPPORTED;
    apply(c, o.runtime);
}
static void apply(Config &c, const tny_runtime_options_v2 &v, bool optional = false) {
    auto o = record(&v, sizeof v, tny_runtime_options_v2_init);
    apply(c, o.base);
    auto task = record(&o.task, sizeof o.task, tny_task_options_v1_init);
    auto name = token(task.name, 64);
    c.extra = copy(task.instructions, 262144);
    if (name.empty() && (!optional || !c.extra.empty())) throw TNY_STATUS_INVALID_ARGUMENT;
    if (!name.empty() && c.extra.empty()) {
        if (name != "review") throw TNY_STATUS_UNSUPPORTED;
        c.extra = "Review the supplied changes for concrete defects. Cite the affected lines and "
                  "explain how to reproduce each issue.";
    }
}
static void apply(Config &c, const tny_runtime_options_v3 &v) {
    apply(c, v.base, true);
    auto i = record(&v.inference, sizeof v.inference, tny_inference_options_v1_init);
    c.effort = token(i.reasoning_effort, 32);
    if (c.effort == "off") c.effort = "none";
    if (c.effort == "light") c.effort = "low";
}
template <class T, class Init>
static int create(const T *p, uint64_t n, tny_runtime **out, tny_error **err, Init init) {
    if (!out) return TNY_STATUS_INVALID_ARGUMENT;
    *out = nullptr;
    return guard(err, [&] {
        auto rt = std::make_unique<tny_runtime>();
        apply(rt->cfg, record(p, n, init));
        *out = rt.release();
        return 0;
    });
}
int tny_runtime_create(const tny_runtime_options_v0 *p, uint64_t n, tny_runtime **out,
                       tny_error **e) {
    return create(p, n, out, e, tny_runtime_options_init);
}
int tny_runtime_create_v1(const tny_runtime_options_v1 *p, uint64_t n, tny_runtime **out,
                          tny_error **e) {
    return create(p, n, out, e, tny_runtime_options_v1_init);
}
int tny_runtime_create_v2(const tny_runtime_options_v2 *p, uint64_t n, tny_runtime **out,
                          tny_error **e) {
    return create(p, n, out, e, tny_runtime_options_v2_init);
}
int tny_runtime_create_v3(const tny_runtime_options_v3 *p, uint64_t n, tny_runtime **out,
                          tny_error **e) {
    return create(p, n, out, e, tny_runtime_options_v3_init);
}

static void capabilities(const Config &cfg, tny_capabilities_v0 &v) {
    v.abi_version = TNY_ABI_VERSION;
    v.schema_version = TNY_CAPABILITY_SCHEMA_VERSION;
    v.provider_selected = TNY_PROVIDER_OPENAI;
    v.provider_available_mask = TNY_PROVIDER_MASK_OPENAI;
    v.threading_model = TNY_THREADING_OWNER_THREAD;
    v.cancel_model = TNY_CANCEL_CROSS_THREAD_ASYNC_WAKE;
    v.feature_enabled_mask =
        TNY_CAP_FEATURE_SHARED_LIBRARY | TNY_CAP_FEATURE_TLS | TNY_CAP_FEATURE_CROSS_THREAD_CANCEL;
    v.feature_available_mask = v.feature_enabled_mask | TNY_CAP_FEATURE_PERSISTENCE |
                               TNY_CAP_FEATURE_TASK_PRESETS | TNY_CAP_FEATURE_REASONING_EFFORT;
    if (cfg.save) v.feature_enabled_mask |= TNY_CAP_FEATURE_PERSISTENCE;
    if (!cfg.effort.empty()) v.feature_enabled_mask |= TNY_CAP_FEATURE_REASONING_EFFORT;
    if (!cfg.extra.empty()) v.feature_enabled_mask |= TNY_CAP_FEATURE_TASK_PRESETS;
    v.library_version = tny_library_version();
    v.linkage = bytes("shared");
    v.platform_family = bytes("posix");
    v.transport = bytes("libcurl");
    v.event_queue_max = 64;
}
template <class T, class Init, class Fill>
static int write_record(T *out, uint64_t n, Init init, Fill fill) {
    T value{};
    if (!out || init(&value, n) || out->struct_size > n || init(&value, out->struct_size))
        return TNY_STATUS_INVALID_ARGUMENT;
    uint32_t size = out->struct_size;
    fill(value);
    value.struct_size = size;
    memcpy(out, &value, std::min(size_t(size), sizeof value));
    return 0;
}
int tny_runtime_get_capabilities(const tny_runtime *r, tny_capabilities_v0 *p, uint64_t n) {
    if (!r || !r->owns()) return TNY_STATUS_BAD_STATE;
    return write_record(p, n, tny_capabilities_init, [&](auto &v) { capabilities(r->cfg, v); });
}
int tny_runtime_get_capabilities_v1(const tny_runtime *r, tny_capabilities_v1 *p, uint64_t n) {
    if (!r || !r->owns()) return TNY_STATUS_BAD_STATE;
    return write_record(p, n, tny_capabilities_v1_init,
                        [&](auto &v) { capabilities(r->cfg, v.base); });
}

struct tny_session {
    tny_runtime &runtime;
    Session session;
    std::mutex mutex;
    std::condition_variable ready;
    std::deque<std::unique_ptr<tny_event>> queue;
    std::atomic_bool cancelled = false;
    bool done = true;
    int fault = 0;
    uint64_t serial = 0;
    string turn_id;
    std::thread worker;
    tny_session(tny_runtime &r, string id) : runtime(r), session(r.cfg, id) {}
    void cancel() {
        // Serialize with the queue's wait predicate to avoid a lost wakeup
        // when the owner cancels a producer blocked on a full queue.
        std::lock_guard lock(mutex);
        cancelled = true;
        ready.notify_all();
    }
    ~tny_session() {
        cancel();
        if (worker.joinable()) worker.join();
        runtime.session = nullptr;
    }
    void post(uint32_t kind, string_view text = {}, const Usage &usage = {}, int error = 0) {
        auto event = std::make_unique<tny_event>();
        auto &v = event->view;
        event->text = text;
        event->id = session.id;
        event->turn = turn_id;
        v.text = bytes(event->text);
        v.turn_id = bytes(event->turn);
        v.session_id = bytes(event->id);
        v.provider = bytes("openai");
        v.schema_version = TNY_EVENT_SCHEMA_VERSION;
        v.kind = kind;
        v.timestamp_ms =
            duration_cast<milliseconds>(system_clock::now().time_since_epoch()).count();
        v.sequence = ++serial;
        v.input_tokens = usage.input;
        v.output_tokens = usage.output;
        v.error_code = error;
        v.stop_reason = cancelled ? TNY_STOP_REASON_INTERRUPTED
                        : error   ? TNY_STOP_REASON_ERROR
                                  : TNY_STOP_REASON_DONE;
        std::unique_lock guard(mutex);
        ready.wait(guard, [&] { return queue.size() < 62 || cancelled; });
        if (cancelled && kind != TNY_EVENT_TURN_END && kind != TNY_EVENT_ERROR) return;
        queue.push_back(std::move(event));
        ready.notify_one();
    }
    void run(string prompt) noexcept {
        int status = 0;
        try {
            IO io;
            io.cancelled = [&] { return cancelled.load(); };
            io.text = [&](string_view t) { post(TNY_EVENT_TEXT_DELTA, t); };
            Result result = turn(session, prompt, io);
            int code = cancelled ? TNY_STATUS_CANCELLED : result.status ? TNY_STATUS_PROTOCOL : 0;
            if (code) post(TNY_EVENT_ERROR, result.error, {}, code);
            else post(TNY_EVENT_USAGE, {}, result.usage);
            post(TNY_EVENT_TURN_END, {}, result.usage, code);
        } catch (const std::bad_alloc &) { status = TNY_STATUS_OOM; } catch (...) {
            status = TNY_STATUS_IO;
        }
        std::lock_guard lock(mutex);
        fault = status;
        done = true;
        ready.notify_all();
    }
};
static int open_session(tny_runtime *r, tny_bytes id, tny_session **out, tny_error **err,
                        bool resume) {
    if (!out) return TNY_STATUS_INVALID_ARGUMENT;
    *out = nullptr;
    if (!r || !r->owns()) return TNY_STATUS_BAD_STATE;
    if (r->session) return TNY_STATUS_BUSY;
    if (resume && (!id.len || !r->cfg.save)) return TNY_STATUS_INVALID_ARGUMENT;
    return guard(err, [&] {
        *out = r->session = new tny_session(*r, copy(id, 16));
        return 0;
    });
}
int tny_session_create(tny_runtime *r, tny_session **out, tny_error **e) {
    return open_session(r, {}, out, e, false);
}
int tny_session_open(tny_runtime *r, tny_bytes id, tny_session **out, tny_error **e) {
    return open_session(r, id, out, e, true);
}
tny_bytes tny_session_id(const tny_session *s) { return s ? bytes(s->session.id) : tny_bytes{}; }
int tny_session_send(tny_session *s, tny_bytes prompt, tny_error **e) {
    if (!s || !s->runtime.owns()) return TNY_STATUS_BAD_STATE;
    return guard(e, [&] {
        auto text = copy(prompt);
        if (text.empty()) return TNY_STATUS_INVALID_ARGUMENT;
        std::lock_guard lock(s->mutex);
        if (!s->done || !s->queue.empty()) return TNY_STATUS_BUSY;
        if (s->worker.joinable()) s->worker.join();
        s->turn_id = random_id();
        s->cancelled = false;
        s->worker = std::thread(&tny_session::run, s, std::move(text));
        s->done = false;
        return 0;
    });
}
int tny_session_next_event(tny_session *s, uint32_t timeout, tny_event **out, tny_error **e) {
    if (!out) return TNY_STATUS_INVALID_ARGUMENT;
    *out = nullptr;
    if (!s || !s->runtime.owns()) return TNY_STATUS_BAD_STATE;
    return guard(e, [&] {
        std::unique_lock lock(s->mutex);
        if (!s->ready.wait_for(lock, milliseconds(timeout),
                               [&] { return !s->queue.empty() || s->done; }))
            return TNY_STATUS_TIMEOUT;
        if (s->queue.empty()) return s->fault ? s->fault : TNY_STATUS_DRAINED;
        *out = s->queue.front().release();
        s->queue.pop_front();
        s->ready.notify_one();
        return TNY_STATUS_EVENT;
    });
}
int tny_session_cancel(tny_session *s, tny_error **e) {
    if (e) *e = nullptr;
    if (!s) return TNY_STATUS_INVALID_ARGUMENT;
    s->cancel();
    return 0;
}
int tny_session_destroy(tny_session **p) {
    if (!p) return TNY_STATUS_INVALID_ARGUMENT;
    if (*p && !(*p)->runtime.owns()) return TNY_STATUS_BAD_STATE;
    delete *p;
    *p = nullptr;
    return 0;
}
void tny_session_free(tny_session *s) { tny_session_destroy(&s); }
int tny_runtime_destroy(tny_runtime **p) {
    if (!p) return TNY_STATUS_INVALID_ARGUMENT;
    if (*p) {
        if (!(*p)->owns()) return TNY_STATUS_BAD_STATE;
        tny_session_free((*p)->session);
        delete *p;
        *p = nullptr;
    }
    return 0;
}
void tny_runtime_free(tny_runtime *r) { tny_runtime_destroy(&r); }
int tny_event_read(const tny_event *e, tny_event_view_v0 *out, uint64_t n) {
    if (!e) return TNY_STATUS_INVALID_ARGUMENT;
    return write_record(out, n, tny_event_view_init, [&](auto &v) { v = e->view; });
}
void tny_event_free(tny_event *e) { delete e; }
uint32_t tny_event_get_kind(const tny_event *e) { return e ? e->view.kind : TNY_EVENT_ERROR; }
tny_bytes tny_event_text(const tny_event *e) { return e ? e->view.text : tny_bytes{}; }
int64_t tny_event_input_tokens(const tny_event *e) { return e ? e->view.input_tokens : 0; }
int64_t tny_event_output_tokens(const tny_event *e) { return e ? e->view.output_tokens : 0; }
uint32_t tny_event_tokens_reported(const tny_event *e) {
    return e && (e->view.input_tokens || e->view.output_tokens);
}
uint32_t tny_event_stop_reason(const tny_event *e) {
    return e ? e->view.stop_reason : TNY_STOP_REASON_ERROR;
}
int tny_event_error_code(const tny_event *e) { return e ? e->view.error_code : 0; }
int tny_runtime_host_monotonic_ms(tny_runtime *r, int64_t *ms, tny_error **e) {
    if (e) *e = nullptr;
    if (!ms || !r || !r->owns()) return TNY_STATUS_INVALID_ARGUMENT;
    *ms = duration_cast<milliseconds>(steady_clock::now().time_since_epoch()).count();
    return 0;
}
int tny_runtime_host_secure_random(tny_runtime *r, void *buf, uint64_t n, tny_error **e) {
    if (!r || !r->owns() || !buf || n > INT64_MAX) return TNY_STATUS_INVALID_ARGUMENT;
    return guard(e, [&] {
        return std::ifstream("/dev/urandom", std::ios::binary).read((char *)buf, n) ? 0
                                                                                    : TNY_STATUS_IO;
    });
}

// Frozen ABI symbols. Retired capabilities are absent from the capability mask.
int32_t tny_toolkit_job_create(tny_bytes, tny_toolkit_job **out_job, tny_error **out_error) {
    if (out_error) *out_error = nullptr;
    if (out_job) *out_job = nullptr;
    return TNY_STATUS_UNSUPPORTED;
}
int32_t tny_toolkit_job_run(tny_toolkit_job *, tny_error **out_error) {
    if (out_error) *out_error = nullptr;
    return TNY_STATUS_UNSUPPORTED;
}
int32_t tny_toolkit_job_cancel(tny_toolkit_job *) { return TNY_STATUS_UNSUPPORTED; }
tny_bytes tny_toolkit_job_result(const tny_toolkit_job *) { return {}; }
int32_t tny_toolkit_job_destroy(tny_toolkit_job **) { return TNY_STATUS_UNSUPPORTED; }
int32_t tny_runtime_set_execution_helper(tny_runtime *, tny_bytes, tny_error **out_error) {
    if (out_error) *out_error = nullptr;
    return TNY_STATUS_UNSUPPORTED;
}
int32_t tny_runtime_set_acp_command(tny_runtime *, tny_bytes, tny_error **error) {
    if (error) *error = nullptr;
    return TNY_STATUS_UNSUPPORTED;
}
int32_t tny_runtime_register_tool(tny_runtime *, const tny_tool_spec_v1 *,
                                  tny_tool_registration **out_registration, tny_error **out_error) {
    if (out_error) *out_error = nullptr;
    if (out_registration) *out_registration = nullptr;
    return TNY_STATUS_UNSUPPORTED;
}
int32_t tny_tool_registration_unregister(tny_tool_registration *, tny_error **out_error) {
    if (out_error) *out_error = nullptr;
    return TNY_STATUS_UNSUPPORTED;
}
uint64_t tny_tool_call_generation(const tny_tool_call *) { return 0; }
int32_t tny_tool_call_complete(tny_tool_call *, uint64_t, const tny_tool_result_v1 *,
                               tny_error **out_error) {
    if (out_error) *out_error = nullptr;
    return TNY_STATUS_UNSUPPORTED;
}
void tny_tool_call_release(tny_tool_call *) {}
int32_t tny_runtime_host_storage_load(tny_runtime *, tny_bytes, uint64_t *, void *, uint64_t,
                                      uint64_t *, tny_error **out_error) {
    if (out_error) *out_error = nullptr;
    return TNY_STATUS_UNSUPPORTED;
}
int32_t tny_runtime_host_storage_store(tny_runtime *, tny_bytes, uint64_t, const void *, uint64_t,
                                       uint64_t *, tny_error **out_error) {
    if (out_error) *out_error = nullptr;
    return TNY_STATUS_UNSUPPORTED;
}
int32_t tny_runtime_host_open_url(tny_runtime *, tny_bytes, tny_error **out_error) {
    if (out_error) *out_error = nullptr;
    return TNY_STATUS_UNSUPPORTED;
}
int32_t tny_runtime_host_notify_scheduler(tny_runtime *, tny_error **out_error) {
    if (out_error) *out_error = nullptr;
    return TNY_STATUS_UNSUPPORTED;
}
int32_t tny_session_steer(tny_session *, tny_bytes, tny_error **out_error) {
    if (out_error) *out_error = nullptr;
    return TNY_STATUS_UNSUPPORTED;
}
int32_t tny_session_respond_permission(tny_session *, tny_bytes, uint32_t, tny_error **out_error) {
    if (out_error) *out_error = nullptr;
    return TNY_STATUS_UNSUPPORTED;
}
tny_bytes tny_event_tool_name(const tny_event *) { return {}; }
tny_bytes tny_event_tool_id(const tny_event *) { return {}; }
tny_bytes tny_event_tool_detail(const tny_event *) { return {}; }
uint32_t tny_event_tool_ok(const tny_event *) { return 0; }
tny_bytes tny_event_permission_id(const tny_event *) { return {}; }
tny_bytes tny_event_permission_summary(const tny_event *) { return {}; }
tny_bytes tny_event_message_type(const tny_event *) { return {}; }
uint32_t tny_event_permission_options(const tny_event *) { return 0; }
tny_bytes tny_event_cost_currency(const tny_event *) { return {}; }
uint32_t tny_event_cost_cumulative(const tny_event *) { return 0; }
