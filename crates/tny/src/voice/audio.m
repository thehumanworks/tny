#import <AVFoundation/AVFoundation.h>
#import <AudioToolbox/AudioToolbox.h>

void tny_mic_access(void *context, void (*reply)(void *, bool)) {
    @autoreleasepool {
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio
            completionHandler:^(BOOL allowed) { reply(context, allowed); }];
    }
}

// Hand ownership back to the Rust task without allocating, blocking or doing I/O.
extern void tny_audio_ready(void *port, AudioQueueBufferRef buffer, UInt32 bytes);

static void recorded(void *port, AudioQueueRef __unused queue, AudioQueueBufferRef buffer,
                     const AudioTimeStamp * __unused time, UInt32 __unused packets,
                     const AudioStreamPacketDescription * __unused descriptions) {
    tny_audio_ready(port, buffer, 0);
}

static void played(void *port, AudioQueueRef __unused queue, AudioQueueBufferRef buffer) {
    tny_audio_ready(port, buffer, buffer->mAudioDataByteSize);
}

// Audio Queue Services converts between the device format and Realtime's mono PCM.
OSStatus tny_audio_open(AudioQueueRef *out, void *port, bool input, UInt32 rate,
                        UInt32 bytes, UInt32 count) {
    const AudioStreamBasicDescription format = {
        .mSampleRate = rate,
        .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kLinearPCMFormatFlagIsSignedInteger | kLinearPCMFormatFlagIsPacked,
        .mBytesPerPacket = 2, .mFramesPerPacket = 1, .mBytesPerFrame = 2,
        .mChannelsPerFrame = 1, .mBitsPerChannel = 16,
    };
    AudioQueueRef q = NULL;
    OSStatus err = input
        ? AudioQueueNewInput(&format, recorded, port, NULL, NULL, 0, &q)
        : AudioQueueNewOutput(&format, played, port, NULL, NULL, 0, &q);
    if (err) return err;
    for (UInt32 i = 0; !err && i < count; ++i) {
        AudioQueueBufferRef buffer;
        err = AudioQueueAllocateBuffer(q, bytes, &buffer);
        if (err) break;
        buffer->mAudioDataByteSize = 0;
        if (input) err = AudioQueueEnqueueBuffer(q, buffer, 0, NULL);
        else tny_audio_ready(port, buffer, 0);
    }
    if (!err && input) err = AudioQueueStart(q, NULL);
    if (err) AudioQueueDispose(q, true);
    else *out = q;
    return err;
}

OSStatus tny_audio_read(AudioQueueRef q, AudioQueueBufferRef b, void *data, UInt32 *size) {
    if (b->mAudioDataByteSize > *size) return kAudio_ParamError;
    *size = b->mAudioDataByteSize;
    memcpy(data, b->mAudioData, *size);
    return AudioQueueEnqueueBuffer(q, b, 0, NULL);
}

OSStatus tny_audio_write(AudioQueueRef q, AudioQueueBufferRef b, const void *data,
                         UInt32 size, bool first) {
    if (size > b->mAudioDataBytesCapacity || size % 2) return kAudio_ParamError;
    memcpy(b->mAudioData, data, size);
    b->mAudioDataByteSize = size;
    OSStatus err = AudioQueueEnqueueBuffer(q, b, 0, NULL);
    return !err && first ? AudioQueueStart(q, NULL) : err;
}

OSStatus tny_audio_running(AudioQueueRef q, UInt32 *running) {
    UInt32 size = sizeof(*running);
    return AudioQueueGetProperty(q, kAudioQueueProperty_IsRunning, running, &size);
}

OSStatus tny_audio_finish(AudioQueueRef q, bool immediate) {
    return immediate ? AudioQueueDispose(q, true) : AudioQueueStop(q, false);
}
