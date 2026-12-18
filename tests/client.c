#include "tny/tny.h"
#include <assert.h>
#include <string.h>

static tny_bytes bytes(const char *s) { return (tny_bytes){s, strlen(s)}; }
int main(int argc, char **argv) {
    assert(argc == 3 || argc == 4);
    tny_bytes version = tny_library_version();
    assert(version.len == strlen(TNY_VERSION) && !memcmp(version.ptr, TNY_VERSION, version.len));
    tny_runtime_options_v0 o;
    assert(tny_runtime_options_init(&o, sizeof o) == 0);
    o.workspace = bytes(argv[1]);
    o.api_key = bytes("fixture");
    o.base_url = bytes(argv[2]);
    if (argc == 4) {
        o.wire_api = bytes(argv[3]);
        o.model = bytes("openai/gpt-6.2-sol");
    }
    tny_runtime *r = NULL;
    assert(tny_runtime_create(&o, sizeof o, &r, NULL) == 0);
    tny_capabilities_v0 caps;
    assert(tny_capabilities_init(&caps, sizeof caps) == 0);
    assert(tny_runtime_get_capabilities(r, &caps, sizeof caps) == 0);
    assert(!(caps.feature_available_mask &
             (TNY_CAP_FEATURE_CUSTOM_TOOLS | TNY_CAP_FEATURE_CODE_EXECUTION |
              TNY_CAP_FEATURE_TERMINAL)));
    assert(tny_runtime_set_execution_helper(r, bytes("/bin/false"), NULL) ==
           TNY_STATUS_UNSUPPORTED);
    tny_session *s = NULL;
    assert(tny_session_create(r, &s, NULL) == 0);
    assert(tny_session_send(s, bytes("first"), NULL) == 0);
    int seen = 0;
    for (;;) {
        tny_event *e = NULL;
        int status = tny_session_next_event(s, 5000, &e, NULL);
        if (status == TNY_STATUS_DRAINED) break;
        assert(status == TNY_STATUS_EVENT && e);
        tny_event_view_v0 v;
        assert(tny_event_view_init(&v, sizeof v) == 0);
        assert(tny_event_read(e, &v, sizeof v) == 0 && v.kind == tny_event_get_kind(e));
        if (v.kind == TNY_EVENT_TEXT_DELTA) {
            assert(v.text.len == 4 && !memcmp(v.text.ptr, "done", 4));
            seen |= 1;
        }
        if (v.kind == TNY_EVENT_USAGE) {
            assert(v.input_tokens == 17 && v.output_tokens == 3);
            seen |= 2;
        }
        if (v.kind == TNY_EVENT_TURN_END) {
            assert(!v.stop_reason);
            seen |= 4;
        }
        tny_event_free(e);
    }
    assert(seen == 7);
    assert(tny_session_send(s, bytes("cancel"), NULL) == 0);
    // Cancel during a stream larger than the event queue. Destruction must
    // wake a blocked producer even if the owner never drains the queue.
    tny_event *first = NULL;
    assert(tny_session_next_event(s, 5000, &first, NULL) == TNY_STATUS_EVENT);
    tny_event_free(first);
    assert(tny_session_cancel(s, NULL) == 0);
    assert(tny_session_destroy(&s) == 0 && !s);
    assert(tny_runtime_destroy(&r) == 0 && !r);
}
