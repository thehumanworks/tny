#include "tny/tny.h"
#include <stdbool.h>
#include <string.h>
#define TNY_RUNTIME_OPTIONS_V0_FROZEN_SIZE   UINT32_C(200)
#define TNY_RUNTIME_OPTIONS_V1_FROZEN_SIZE   UINT32_C(280)
#define TNY_TASK_OPTIONS_V1_FROZEN_SIZE      UINT32_C(72)
#define TNY_RUNTIME_OPTIONS_V2_FROZEN_SIZE   UINT32_C(424)
#define TNY_INFERENCE_OPTIONS_V1_FROZEN_SIZE UINT32_C(72)
#define TNY_RUNTIME_OPTIONS_V3_FROZEN_SIZE   UINT32_C(568)
#define TNY_HOST_SERVICES_V1_FROZEN_SIZE     UINT32_C(136)
#define TNY_TOOL_SPEC_V1_FROZEN_SIZE         UINT32_C(160)
#define TNY_TOOL_RESULT_V1_FROZEN_SIZE       UINT32_C(64)
#define TNY_CAPABILITIES_V0_FROZEN_SIZE      UINT32_C(240)
#define TNY_CAPABILITIES_V1_FROZEN_SIZE      UINT32_C(344)
#define TNY_EVENT_VIEW_V0_FROZEN_SIZE        UINT32_C(328)

#define TNY_RUNTIME_OPTIONS_V0_MIN_SIZE   UINT32_C(40)
#define TNY_RUNTIME_OPTIONS_V1_MIN_SIZE   UINT32_C(208)
#define TNY_TASK_OPTIONS_V1_MIN_SIZE      UINT32_C(40)
#define TNY_RUNTIME_OPTIONS_V2_MIN_SIZE   UINT32_C(360)
#define TNY_INFERENCE_OPTIONS_V1_MIN_SIZE UINT32_C(24)
#define TNY_RUNTIME_OPTIONS_V3_MIN_SIZE   UINT32_C(504)
#define TNY_HOST_SERVICES_V1_MIN_SIZE     UINT32_C(16)
#define TNY_TOOL_SPEC_V1_MIN_SIZE         UINT32_C(96)
#define TNY_TOOL_RESULT_V1_MIN_SIZE       UINT32_C(32)
#define TNY_CAPABILITIES_V0_MIN_SIZE      UINT32_C(32)
#define TNY_CAPABILITIES_V1_MIN_SIZE      UINT32_C(248)
#define TNY_EVENT_VIEW_V0_MIN_SIZE        UINT32_C(32)

_Static_assert(sizeof(tny_runtime_options_v0) == TNY_RUNTIME_OPTIONS_V0_FROZEN_SIZE,
               "ABI 1 runtime-options-v0 size drift");
_Static_assert(sizeof(tny_runtime_options_v1) == TNY_RUNTIME_OPTIONS_V1_FROZEN_SIZE,
               "ABI 1 runtime-options-v1 size drift");
_Static_assert(sizeof(tny_task_options_v1) == TNY_TASK_OPTIONS_V1_FROZEN_SIZE,
               "ABI 1 task-options-v1 size drift");
_Static_assert(sizeof(tny_runtime_options_v2) == TNY_RUNTIME_OPTIONS_V2_FROZEN_SIZE,
               "ABI 1 runtime-options-v2 size drift");
_Static_assert(sizeof(tny_inference_options_v1) == TNY_INFERENCE_OPTIONS_V1_FROZEN_SIZE,
               "ABI 1 inference-options-v1 size drift");
_Static_assert(sizeof(tny_runtime_options_v3) == TNY_RUNTIME_OPTIONS_V3_FROZEN_SIZE,
               "ABI 1 runtime-options-v3 size drift");
_Static_assert(sizeof(tny_host_services_v1) == TNY_HOST_SERVICES_V1_FROZEN_SIZE,
               "ABI 1 host-services-v1 size drift");
_Static_assert(sizeof(tny_tool_spec_v1) == TNY_TOOL_SPEC_V1_FROZEN_SIZE,
               "ABI 1 tool-spec-v1 size drift");
_Static_assert(sizeof(tny_tool_result_v1) == TNY_TOOL_RESULT_V1_FROZEN_SIZE,
               "ABI 1 tool-result-v1 size drift");
_Static_assert(sizeof(tny_capabilities_v0) == TNY_CAPABILITIES_V0_FROZEN_SIZE,
               "ABI 1 capabilities-v0 size drift");
_Static_assert(sizeof(tny_capabilities_v1) == TNY_CAPABILITIES_V1_FROZEN_SIZE,
               "ABI 1 capabilities-v1 size drift");
_Static_assert(sizeof(tny_event_view_v0) == TNY_EVENT_VIEW_V0_FROZEN_SIZE,
               "ABI 1 event-view-v0 size drift");

static const uint32_t OPTIONS0_BOUNDARIES[] = {40, 56, 72, 88, 104, 120, 136, 200};
static const uint32_t OPTIONS1_BOUNDARIES[] = {208, 216, 280};
/* Reserved tails remain opaque: only their start and the complete frozen
 * record are accepted as caller capacities. */
static const uint32_t TASK1_BOUNDARIES[] = {40, 72};
static const uint32_t OPTIONS2_BOUNDARIES[] = {360, 424};
static const uint32_t INFERENCE1_BOUNDARIES[] = {24, 72};
static const uint32_t OPTIONS3_BOUNDARIES[] = {504, 568};
static const uint32_t HOST1_BOUNDARIES[] = {16, 24, 32, 40, 48, 56, 64, 72, 136};
static const uint32_t TOOL_SPEC1_BOUNDARIES[] = {96, 160};
static const uint32_t TOOL_RESULT1_BOUNDARIES[] = {32, 64};
static const uint32_t CAPS0_BOUNDARIES[] = {32, 40,  48,  56,  60,  64,  72, 80,
                                            96, 112, 128, 144, 160, 176, 240};
static const uint32_t CAPS1_BOUNDARIES[] = {248, 252, 256, 264, 272, 280, 344};
static const uint32_t EVENT0_BOUNDARIES[] = {32,  40,  48,  56,  64,  72,  80,  88,  104, 120,
                                             136, 152, 168, 184, 200, 216, 232, 248, 264, 328};

#define ARRAY_COUNT(value) (sizeof(value) / sizeof((value)[0]))

static bool record_size_boundary(uint64_t size, uint32_t frozen, const uint32_t *boundaries,
                                 size_t count) {
    if (size >= frozen) return size <= UINT32_MAX;
    for (size_t index = 0; index < count; index++)
        if (size == boundaries[index]) return true;
    return false;
}
static int32_t init_sized_prefix(void *value, uint64_t capacity, uint32_t minimum, uint32_t frozen,
                                 const uint32_t *boundaries, size_t boundary_count,
                                 uint32_t *struct_size) {
    if (!value || capacity < minimum || capacity > UINT32_MAX) return TNY_STATUS_INVALID_ARGUMENT;
    if (!record_size_boundary(capacity, frozen, boundaries, boundary_count))
        return TNY_STATUS_INVALID_ARGUMENT;
    size_t clear = capacity < frozen ? (size_t)capacity : (size_t)frozen;
    memset(value, 0, clear);
    *struct_size = (uint32_t)capacity;
    return TNY_STATUS_OK;
}

static void runtime_options_defaults(tny_runtime_options_v0 *o, uint32_t declared_size) {
    o->struct_size = declared_size;
    o->permission_mode = TNY_PERMISSION_ASK;
    o->max_steps = 0; /* unlimited; embedders opt into a cap */
    o->max_tool_result_bytes = 32768;
}

int32_t tny_runtime_options_init(tny_runtime_options_v0 *o, uint64_t capacity) {
    int32_t status = init_sized_prefix(
        o, capacity, TNY_RUNTIME_OPTIONS_V0_MIN_SIZE, TNY_RUNTIME_OPTIONS_V0_FROZEN_SIZE,
        OPTIONS0_BOUNDARIES, ARRAY_COUNT(OPTIONS0_BOUNDARIES), o ? &o->struct_size : NULL);
    if (status == TNY_STATUS_OK) runtime_options_defaults(o, (uint32_t)capacity);
    return status;
}

int32_t tny_runtime_options_v1_init(tny_runtime_options_v1 *o, uint64_t capacity) {
    int32_t status = init_sized_prefix(
        o, capacity, TNY_RUNTIME_OPTIONS_V1_MIN_SIZE, TNY_RUNTIME_OPTIONS_V1_FROZEN_SIZE,
        OPTIONS1_BOUNDARIES, ARRAY_COUNT(OPTIONS1_BOUNDARIES), o ? &o->struct_size : NULL);
    if (status != TNY_STATUS_OK) return status;
    o->abi_version = TNY_RUNTIME_OPTIONS_ABI_VERSION;
    runtime_options_defaults(&o->runtime, TNY_RUNTIME_OPTIONS_V0_FROZEN_SIZE);
    return TNY_STATUS_OK;
}

int32_t tny_task_options_v1_init(tny_task_options_v1 *o, uint64_t capacity) {
    int32_t status = init_sized_prefix(o, capacity, TNY_TASK_OPTIONS_V1_MIN_SIZE,
                                       TNY_TASK_OPTIONS_V1_FROZEN_SIZE, TASK1_BOUNDARIES,
                                       ARRAY_COUNT(TASK1_BOUNDARIES), o ? &o->struct_size : NULL);
    if (status == TNY_STATUS_OK) o->abi_version = TNY_TASK_OPTIONS_ABI_VERSION;
    return status;
}

int32_t tny_runtime_options_v2_init(tny_runtime_options_v2 *o, uint64_t capacity) {
    int32_t status = init_sized_prefix(
        o, capacity, TNY_RUNTIME_OPTIONS_V2_MIN_SIZE, TNY_RUNTIME_OPTIONS_V2_FROZEN_SIZE,
        OPTIONS2_BOUNDARIES, ARRAY_COUNT(OPTIONS2_BOUNDARIES), o ? &o->struct_size : NULL);
    if (status != TNY_STATUS_OK) return status;
    /* The accepted minimum prefix ends immediately after task.  Initialize
     * only fields within that prefix: callers are allowed to allocate exactly
     * capacity bytes, so the full-record helper must never touch their
     * reserved tail. */
    o->abi_version = TNY_RUNTIME_OPTIONS_ABI_VERSION;
    o->base.abi_version = TNY_RUNTIME_OPTIONS_ABI_VERSION;
    o->base.struct_size = TNY_RUNTIME_OPTIONS_V1_FROZEN_SIZE;
    runtime_options_defaults(&o->base.runtime, TNY_RUNTIME_OPTIONS_V0_FROZEN_SIZE);
    o->task.abi_version = TNY_TASK_OPTIONS_ABI_VERSION;
    o->task.struct_size = TNY_TASK_OPTIONS_V1_FROZEN_SIZE;
    return TNY_STATUS_OK;
}

int32_t tny_inference_options_v1_init(tny_inference_options_v1 *o, uint64_t capacity) {
    int32_t status = init_sized_prefix(
        o, capacity, TNY_INFERENCE_OPTIONS_V1_MIN_SIZE, TNY_INFERENCE_OPTIONS_V1_FROZEN_SIZE,
        INFERENCE1_BOUNDARIES, ARRAY_COUNT(INFERENCE1_BOUNDARIES), o ? &o->struct_size : NULL);
    if (status == TNY_STATUS_OK) o->abi_version = TNY_INFERENCE_OPTIONS_ABI_VERSION;
    return status;
}

int32_t tny_runtime_options_v3_init(tny_runtime_options_v3 *o, uint64_t capacity) {
    int32_t status = init_sized_prefix(
        o, capacity, TNY_RUNTIME_OPTIONS_V3_MIN_SIZE, TNY_RUNTIME_OPTIONS_V3_FROZEN_SIZE,
        OPTIONS3_BOUNDARIES, ARRAY_COUNT(OPTIONS3_BOUNDARIES), o ? &o->struct_size : NULL);
    if (status != TNY_STATUS_OK) return status;
    /* As for v2: the minimum prefix ends after the inference record, so only
     * fields inside it are initialized and the caller's reserved tail is
     * never touched. */
    o->abi_version = TNY_RUNTIME_OPTIONS_ABI_VERSION;
    o->base.abi_version = TNY_RUNTIME_OPTIONS_ABI_VERSION;
    o->base.struct_size = TNY_RUNTIME_OPTIONS_V2_FROZEN_SIZE;
    o->base.base.abi_version = TNY_RUNTIME_OPTIONS_ABI_VERSION;
    o->base.base.struct_size = TNY_RUNTIME_OPTIONS_V1_FROZEN_SIZE;
    runtime_options_defaults(&o->base.base.runtime, TNY_RUNTIME_OPTIONS_V0_FROZEN_SIZE);
    o->base.task.abi_version = TNY_TASK_OPTIONS_ABI_VERSION;
    o->base.task.struct_size = TNY_TASK_OPTIONS_V1_FROZEN_SIZE;
    o->inference.abi_version = TNY_INFERENCE_OPTIONS_ABI_VERSION;
    o->inference.struct_size = TNY_INFERENCE_OPTIONS_V1_FROZEN_SIZE;
    return TNY_STATUS_OK;
}

int32_t tny_host_services_v1_init(tny_host_services_v1 *services, uint64_t capacity) {
    int32_t status = init_sized_prefix(
        services, capacity, TNY_HOST_SERVICES_V1_MIN_SIZE, TNY_HOST_SERVICES_V1_FROZEN_SIZE,
        HOST1_BOUNDARIES, ARRAY_COUNT(HOST1_BOUNDARIES), services ? &services->struct_size : NULL);
    if (status == TNY_STATUS_OK) services->abi_version = TNY_HOST_SERVICES_ABI_VERSION;
    return status;
}

int32_t tny_tool_spec_v1_init(tny_tool_spec_v1 *spec, uint64_t capacity) {
    int32_t status =
        init_sized_prefix(spec, capacity, TNY_TOOL_SPEC_V1_MIN_SIZE, TNY_TOOL_SPEC_V1_FROZEN_SIZE,
                          TOOL_SPEC1_BOUNDARIES, ARRAY_COUNT(TOOL_SPEC1_BOUNDARIES),
                          spec ? &spec->struct_size : NULL);
    if (status != TNY_STATUS_OK) return status;
    spec->abi_version = TNY_TOOL_SPEC_ABI_VERSION;
    spec->max_argument_bytes = TNY_CUSTOM_TOOL_ARGUMENTS_MAX;
    spec->max_result_bytes = TNY_CUSTOM_TOOL_RESULT_MAX;
    return TNY_STATUS_OK;
}

int32_t tny_tool_result_v1_init(tny_tool_result_v1 *result, uint64_t capacity) {
    int32_t status = init_sized_prefix(result, capacity, TNY_TOOL_RESULT_V1_MIN_SIZE,
                                       TNY_TOOL_RESULT_V1_FROZEN_SIZE, TOOL_RESULT1_BOUNDARIES,
                                       ARRAY_COUNT(TOOL_RESULT1_BOUNDARIES),
                                       result ? &result->struct_size : NULL);
    if (status == TNY_STATUS_OK) result->abi_version = TNY_TOOL_RESULT_ABI_VERSION;
    return status;
}

int32_t tny_capabilities_init(tny_capabilities_v0 *capabilities, uint64_t capacity) {
    return init_sized_prefix(capabilities, capacity, TNY_CAPABILITIES_V0_MIN_SIZE,
                             TNY_CAPABILITIES_V0_FROZEN_SIZE, CAPS0_BOUNDARIES,
                             ARRAY_COUNT(CAPS0_BOUNDARIES),
                             capabilities ? &capabilities->struct_size : NULL);
}

int32_t tny_capabilities_v1_init(tny_capabilities_v1 *capabilities, uint64_t capacity) {
    int32_t status = init_sized_prefix(capabilities, capacity, TNY_CAPABILITIES_V1_MIN_SIZE,
                                       TNY_CAPABILITIES_V1_FROZEN_SIZE, CAPS1_BOUNDARIES,
                                       ARRAY_COUNT(CAPS1_BOUNDARIES),
                                       capabilities ? &capabilities->struct_size : NULL);
    if (status != TNY_STATUS_OK) return status;
    capabilities->abi_version = 1;
    capabilities->base.struct_size = sizeof capabilities->base;
    return TNY_STATUS_OK;
}

int32_t tny_event_view_init(tny_event_view_v0 *view, uint64_t capacity) {
    return init_sized_prefix(view, capacity, TNY_EVENT_VIEW_V0_MIN_SIZE,
                             TNY_EVENT_VIEW_V0_FROZEN_SIZE, EVENT0_BOUNDARIES,
                             ARRAY_COUNT(EVENT0_BOUNDARIES), view ? &view->struct_size : NULL);
}
