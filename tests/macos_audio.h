// Compile only into the macOS test copy. Replace the hardware and TCC boundary,
// leaving the CLI, permission handoff, native queue callbacks and PCM copies intact.
#import <AVFoundation/AVFoundation.h>
#import <AudioToolbox/AudioToolbox.h>

@interface TestPermission : NSObject
@end
@implementation TestPermission
+ (void)requestAccessForMediaType:(AVMediaType)type completionHandler:(void (^)(BOOL))answer {
    if (![type isEqual:AVMediaTypeAudio]) abort();
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        answer(getenv("ALLOW_TEST_MIC") != NULL);
    });
}
@end
#define AVCaptureDevice TestPermission

typedef struct {
    void *port;
    AudioQueueInputCallback input;
    AudioQueueOutputCallback output;
    AudioQueueBufferRef buffers[6];
    unsigned count;
    bool started;
    bool draining;
} Device;

static OSStatus create(const AudioStreamBasicDescription *f, AudioQueueInputCallback input,
                       AudioQueueOutputCallback output, void *port, AudioQueueRef *out) {
    if (f->mSampleRate != 24000 || f->mChannelsPerFrame != 1 || f->mBitsPerChannel != 16 ||
        f->mFormatID != kAudioFormatLinearPCM || f->mBytesPerFrame != 2) abort();
    Device *d = calloc(1, sizeof(*d));
    d->port = port;
    d->input = input;
    d->output = output;
    *out = (AudioQueueRef)d;
    return 0;
}
#define AudioQueueNewInput(f, cb, p, l, m, flags, out) create(f, cb, NULL, p, out)
#define AudioQueueNewOutput(f, cb, p, l, m, flags, out) create(f, NULL, cb, p, out)

static OSStatus allocate(Device *d, UInt32 bytes, AudioQueueBufferRef *out) {
    if (bytes != 960 || d->count >= 6) abort();
    AudioQueueBuffer b = { .mAudioDataBytesCapacity = bytes, .mAudioData = malloc(bytes) };
    *out = malloc(sizeof(b));
    memcpy(*out, &b, sizeof(b));
    d->buffers[d->count++] = *out;
    return 0;
}
#define AudioQueueAllocateBuffer(q, size, out) allocate((Device *)q, size, out)

static OSStatus start(Device *d) {
    if (d->started || d->count != 6) abort();
    d->started = true;
    if (d->input) {
        AudioQueueBufferRef b = d->buffers[0];
        b->mAudioDataByteSize = b->mAudioDataBytesCapacity;
        for (int i = 0; i < 480; i++) ((int16_t *)b->mAudioData)[i] = 0x3412;
        AudioTimeStamp time = {0};
        d->input(d->port, (AudioQueueRef)d, b, &time, 0, NULL);
    }
    return 0;
}
#define AudioQueueStart(q, time) start((Device *)q)

static OSStatus enqueue(Device *d, AudioQueueBufferRef b) {
    if (d->output) {
        FILE *fp = fopen("playback.raw", "ab");
        fwrite(b->mAudioData, 1, b->mAudioDataByteSize, fp);
        fclose(fp);
        d->output(d->port, (AudioQueueRef)d, b);
    }
    return 0;
}
#define AudioQueueEnqueueBuffer(q, b, n, desc) enqueue((Device *)q, b)
#define AudioQueueStop(q, now) (((Device *)q)->draining = true, 0)
#define AudioQueueGetProperty(q, prop, value, size) ((void)(q), (void)(size), *(UInt32 *)(value) = 0, 0)

static OSStatus dispose(Device *d) {
    if (!d->started || (d->output && !d->draining)) abort();
    for (unsigned i = 0; i < d->count; i++) {
        free(d->buffers[i]->mAudioData);
        free(d->buffers[i]);
    }
    FILE *fp = fopen("closed", "a");
    fputs(d->input ? "mic\n" : "speaker\n", fp);
    fclose(fp);
    free(d);
    return 0;
}
#define AudioQueueDispose(q, now) dispose((Device *)q)
