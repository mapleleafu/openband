/*
 * macos_bridge.m — Thin Objective-C bridge for IOBluetooth (SDP + RFCOMM)
 * and CoreAudio HAL custom property IPC with OpenBandMic.driver.
 */

#import <Foundation/Foundation.h>
#import <IOBluetooth/IOBluetooth.h>
#import <CoreAudio/CoreAudio.h>
#import <CoreFoundation/CoreFoundation.h>
#include <stdint.h>
#include <string.h>

typedef struct {
    char name[128];
    char address[32];
    uint8_t rfcomm_channel;
} ObBtDevice;

typedef void (*ObDataCallback)(void *ctx, const uint8_t *data, size_t len);
typedef void (*ObClosedCallback)(void *ctx);

static const uint8_t kAmaUuidBytes[16] = {
    0x93, 0x1c, 0x7e, 0x8a, 0x54, 0x0f, 0x46, 0x86,
    0xb7, 0x98, 0xe8, 0xdf, 0x0a, 0x2a, 0xd9, 0xf7
};

/* Scan paired & connected Bluetooth Classic devices for AMA SDP UUID */
int ob_macos_scan_ama_devices(ObBtDevice *out_list, int max_count) {
    @autoreleasepool {
        if (!out_list || max_count <= 0) return 0;
        IOBluetoothSDPUUID *amaUuid = [IOBluetoothSDPUUID uuidWithBytes:kAmaUuidBytes length:16];
        NSArray *paired = [IOBluetoothDevice pairedDevices];
        int found = 0;

        for (IOBluetoothDevice *dev in paired) {
            if (found >= max_count) break;
            if (![dev isConnected]) continue;

            IOBluetoothSDPServiceRecord *rec = [dev getServiceRecordForUUID:amaUuid];
            if (!rec) {
                [dev performSDPQuery:nil];
                /* Brief pump to allow cached/sync SDP attributes to populate */
                [[NSRunLoop currentRunLoop] runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.8]];
                rec = [dev getServiceRecordForUUID:amaUuid];
            }
            if (!rec) continue;

            BluetoothRFCOMMChannelID chId = 0;
            if ([rec getRFCOMMChannelID:&chId] != kIOReturnSuccess || chId == 0) continue;

            memset(&out_list[found], 0, sizeof(ObBtDevice));
            const char *name = [[dev nameOrAddress] UTF8String];
            const char *addr = [[dev addressString] UTF8String];
            if (name) strlcpy(out_list[found].name, name, sizeof(out_list[found].name));
            if (addr) strlcpy(out_list[found].address, addr, sizeof(out_list[found].address));
            out_list[found].rfcomm_channel = (uint8_t)chId;
            found++;
        }
        return found;
    }
}

/* --- RFCOMM Client Wrapper --- */

@interface ObRfcommDelegate : NSObject <IOBluetoothRFCOMMChannelDelegate>
@property (nonatomic, assign) ObDataCallback onData;
@property (nonatomic, assign) ObClosedCallback onClosed;
@property (nonatomic, assign) void *ctx;
@end

@implementation ObRfcommDelegate
- (void)rfcommChannelData:(IOBluetoothRFCOMMChannel *)rfcommChannel
                     data:(void *)dataPointer
                   length:(size_t)dataLength {
    (void)rfcommChannel;
    if (self.onData && dataPointer && dataLength > 0) {
        self.onData(self.ctx, (const uint8_t *)dataPointer, dataLength);
    }
}

- (void)rfcommChannelClosed:(IOBluetoothRFCOMMChannel *)rfcommChannel {
    (void)rfcommChannel;
    if (self.onClosed) {
        self.onClosed(self.ctx);
    }
}
@end

typedef struct {
    void *channel_retained;   /* CFBridgingRetain(IOBluetoothRFCOMMChannel) */
    void *delegate_retained;  /* CFBridgingRetain(ObRfcommDelegate) */
} ObRfcommHandle;

void *ob_macos_rfcomm_open(const char *address,
                           uint8_t channel_id,
                           ObDataCallback on_data,
                           ObClosedCallback on_closed,
                           void *ctx) {
    @autoreleasepool {
        if (!address) return NULL;
        NSString *addrStr = [NSString stringWithUTF8String:address];
        IOBluetoothDevice *dev = [IOBluetoothDevice deviceWithAddressString:addrStr];
        if (!dev || ![dev isConnected]) return NULL;

        ObRfcommDelegate *del = [[ObRfcommDelegate alloc] init];
        del.onData = on_data;
        del.onClosed = on_closed;
        del.ctx = ctx;

        IOBluetoothRFCOMMChannel *ch = nil;
        IOReturn res = [dev openRFCOMMChannelSync:&ch withChannelID:channel_id delegate:del];
        if (res != kIOReturnSuccess || !ch) {
            return NULL;
        }

        ObRfcommHandle *h = (ObRfcommHandle *)calloc(1, sizeof(ObRfcommHandle));
        h->channel_retained = (void *)CFBridgingRetain(ch);
        h->delegate_retained = (void *)CFBridgingRetain(del);
        return h;
    }
}

int ob_macos_rfcomm_write(void *handle, const uint8_t *data, size_t len) {
    @autoreleasepool {
        if (!handle || !data || len == 0) return -1;
        ObRfcommHandle *h = (ObRfcommHandle *)handle;
        IOBluetoothRFCOMMChannel *ch = (__bridge IOBluetoothRFCOMMChannel *)h->channel_retained;
        if (!ch || ![ch isOpen]) return -1;
        IOReturn res = [ch writeSync:(void *)data length:(UInt16)len];
        return (res == kIOReturnSuccess) ? 0 : (int)res;
    }
}

void ob_macos_rfcomm_pump(double seconds) {
    @autoreleasepool {
        [[NSRunLoop currentRunLoop] runUntilDate:[NSDate dateWithTimeIntervalSinceNow:seconds]];
    }
}

void ob_macos_rfcomm_close(void *handle) {
    @autoreleasepool {
        if (!handle) return;
        ObRfcommHandle *h = (ObRfcommHandle *)handle;
        if (h->channel_retained) {
            IOBluetoothRFCOMMChannel *ch = (IOBluetoothRFCOMMChannel *)CFBridgingRelease(h->channel_retained);
            [ch setDelegate:nil];
            [ch closeChannel];
        }
        if (h->delegate_retained) {
            (void)CFBridgingRelease(h->delegate_retained);
        }
        free(h);
    }
}

/* --- CoreAudio HAL IPC with OpenBandMic.driver --- */

#define kProp_PushAudio    'OBau'
#define kProp_ClientCount  'OBst'
#define kProp_ClearBuffer  'OBcl'

uint32_t ob_macos_find_virtual_mic(void) {
    AudioObjectPropertyAddress addr = {
        kAudioHardwarePropertyTranslateUIDToDevice,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain
    };
    CFStringRef uid = CFSTR("com.openband.virtualmic.device");
    AudioDeviceID devID = kAudioObjectUnknown;
    UInt32 size = sizeof(devID);
    OSStatus err = AudioObjectGetPropertyData(kAudioObjectSystemObject, &addr, sizeof(uid), &uid, &size, &devID);
    if (err != noErr || devID == kAudioObjectUnknown) {
        return 0;
    }
    return (uint32_t)devID;
}

int ob_macos_mic_push_audio(uint32_t dev_id, const float *samples, size_t count) {
    if (dev_id == 0 || !samples || count == 0) return -1;
    AudioObjectPropertyAddress addr = {
        kProp_PushAudio,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain
    };
    CFDataRef data = CFDataCreateWithBytesNoCopy(
        kCFAllocatorDefault,
        (const UInt8 *)samples,
        (CFIndex)(count * sizeof(float)),
        kCFAllocatorNull
    );
    if (!data) return -1;
    CFPropertyListRef plist = data;
    OSStatus err = AudioObjectSetPropertyData(dev_id, &addr, 0, NULL, sizeof(plist), &plist);
    CFRelease(data);
    return (err == noErr) ? 0 : (int)err;
}

int ob_macos_mic_clear(uint32_t dev_id) {
    if (dev_id == 0) return -1;
    AudioObjectPropertyAddress addr = {
        kProp_ClearBuffer,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain
    };
    SInt32 one = 1;
    CFNumberRef num = CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt32Type, &one);
    CFPropertyListRef plist = num;
    OSStatus err = AudioObjectSetPropertyData(dev_id, &addr, 0, NULL, sizeof(plist), &plist);
    CFRelease(num);
    return (err == noErr) ? 0 : (int)err;
}

int ob_macos_mic_client_count(uint32_t dev_id) {
    if (dev_id == 0) return 0;
    AudioObjectPropertyAddress addr = {
        kProp_ClientCount,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain
    };
    CFPropertyListRef plist = NULL;
    UInt32 size = sizeof(plist);
    OSStatus err = AudioObjectGetPropertyData(dev_id, &addr, 0, NULL, &size, &plist);
    if (err != noErr || !plist) return 0;
    SInt32 count = 0;
    if (CFGetTypeID(plist) == CFNumberGetTypeID()) {
        CFNumberGetValue((CFNumberRef)plist, kCFNumberSInt32Type, &count);
    }
    CFRelease(plist);
    return (int)count;
}

uint32_t ob_macos_get_default_input(void) {
    AudioObjectPropertyAddress addr = {
        kAudioHardwarePropertyDefaultInputDevice,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain
    };
    AudioDeviceID dev = kAudioObjectUnknown;
    UInt32 size = sizeof(dev);
    OSStatus err = AudioObjectGetPropertyData(kAudioObjectSystemObject, &addr, 0, NULL, &size, &dev);
    return (err == noErr && dev != kAudioObjectUnknown) ? (uint32_t)dev : 0;
}

int ob_macos_set_default_input(uint32_t dev_id) {
    if (dev_id == 0) return -1;
    AudioObjectPropertyAddress addr = {
        kAudioHardwarePropertyDefaultInputDevice,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain
    };
    AudioDeviceID target = (AudioDeviceID)dev_id;
    OSStatus err = AudioObjectSetPropertyData(kAudioObjectSystemObject, &addr, 0, NULL, sizeof(target), &target);
    return (err == noErr) ? 0 : (int)err;
}
