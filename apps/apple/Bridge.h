#ifndef TNY_APPLE_BRIDGE_H
#define TNY_APPLE_BRIDGE_H
#include <stdbool.h>

// Private, synchronous ABI. All arguments are borrowed for the call.
// Close each successful open once. Free each returned string once.
typedef struct TnyReply TnyReply;
TnyReply * _Nullable tny_reply_open(const char * _Nonnull source, bool complete, bool standalone);
char * _Nullable tny_reply_call(TnyReply * _Nonnull handle, const char * _Nonnull request);
void tny_reply_close(TnyReply * _Nonnull handle);
void tny_string_free(char * _Nonnull result);
#endif
