/*
 * OpenBandMic.c — Input-only macOS CoreAudio AudioServerPlugIn ("OpenBand Stereo Mic")
 *
 * Exposes a 48 kHz mono Float32 virtual microphone that receives audio from the
 * user-space `openband` daemon via CoreAudio's sanctioned custom property IPC
 * (`kAudioServerPlugInCustomPropertyDataTypeCFPropertyList`), avoiding sandbox
 * shared-memory hacks and avoiding any extra output device clutter.
 */

#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CoreFoundation.h>
#include <mach/mach_time.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <string.h>

#define kPlugIn_BundleID            "com.openband.virtualmic"
#define kDevice_UID                 "com.openband.virtualmic.device"
#define kDevice_ModelUID            "com.openband.virtualmic.model"
#define kDevice_Name                "OpenBand Stereo Mic"
#define kDevice_Manufacturer        "OpenBand"

#define kObjectID_PlugIn            kAudioObjectPlugInObject
#define kObjectID_Device            2
#define kObjectID_Stream_Input      3

/* Custom properties on kObjectID_Device */
#define kProp_PushAudio             'OBau'  /* writable CFDataRef of Float32 48kHz mono samples */
#define kProp_ClientCount           'OBst'  /* read-only CFNumberRef (SInt32) active IO clients */
#define kProp_ClearBuffer           'OBcl'  /* writable CFNumberRef to flush ring buffer */

#define kSampleRate                 48000.0
#define kChannels                   1
#define kClockPeriodFrames          4096
#define kRingCapacity               65536   /* power of 2 (~1.36s @ 48kHz) */
#define kRingMask                   (kRingCapacity - 1)
#define kMaxLatencyFrames           7680    /* ~160ms max backlog before trimming */

static AudioServerPlugInHostRef gHost = NULL;
static pthread_mutex_t gStateMutex = PTHREAD_MUTEX_INITIALIZER;
static uint32_t gIOClientCount = 0;
static uint64_t gAnchorHostTime = 0;
static Float64 gHostTicksPerFrame = 0.0;
static uint64_t gClockSeed = 1;
static uint32_t gRefCount = 0;

/* Lock-free SPSC-style ring buffer (single writer via SetPropertyData, single reader in DoIOOperation) */
static float gRingBuf[kRingCapacity];
static _Atomic uint64_t gRingWrite = 0;
static _Atomic uint64_t gRingRead = 0;

static void RingClear(void) {
    uint64_t w = atomic_load_explicit(&gRingWrite, memory_order_acquire);
    atomic_store_explicit(&gRingRead, w, memory_order_release);
}

static void RingPush(const float *samples, size_t count) {
    if (!samples || count == 0) return;

    uint64_t w = atomic_load_explicit(&gRingWrite, memory_order_relaxed);
    uint64_t r = atomic_load_explicit(&gRingRead, memory_order_acquire);

    /* Keep latency bounded by dropping oldest samples if backlog exceeds kMaxLatencyFrames */
    if (w >= r && (w - r) + count > kMaxLatencyFrames) {
        uint64_t target_r = (w + count > kMaxLatencyFrames) ? (w + count - kMaxLatencyFrames) : 0;
        if (target_r > r) {
            atomic_store_explicit(&gRingRead, target_r, memory_order_release);
        }
    }

    for (size_t i = 0; i < count; i++) {
        gRingBuf[(w + i) & kRingMask] = samples[i];
    }
    atomic_store_explicit(&gRingWrite, w + count, memory_order_release);
}

static void RingPop(float *out, size_t count) {
    uint64_t r = atomic_load_explicit(&gRingRead, memory_order_relaxed);
    uint64_t w = atomic_load_explicit(&gRingWrite, memory_order_acquire);

    uint64_t avail = (w > r) ? (w - r) : 0;
    size_t to_read = (avail < count) ? (size_t)avail : count;

    for (size_t i = 0; i < to_read; i++) {
        out[i] = gRingBuf[(r + i) & kRingMask];
    }
    if (to_read < count) {
        memset(out + to_read, 0, (count - to_read) * sizeof(float));
    }
    atomic_store_explicit(&gRingRead, r + to_read, memory_order_release);
}

/* --- COM / IUnknown --- */

static AudioServerPlugInDriverInterface gDriverInterface;
static AudioServerPlugInDriverInterface *gDriverInterfacePtr = &gDriverInterface;

static HRESULT STDMETHODCALLTYPE OB_QueryInterface(void *inDriver, REFIID inUUID, LPVOID *outInterface) {
    (void)inDriver;
    CFUUIDRef req = CFUUIDCreateFromUUIDBytes(NULL, inUUID);
    Boolean match = CFEqual(req, IUnknownUUID) || CFEqual(req, kAudioServerPlugInDriverInterfaceUUID);
    CFRelease(req);
    if (match) {
        pthread_mutex_lock(&gStateMutex);
        gRefCount++;
        pthread_mutex_unlock(&gStateMutex);
        *outInterface = &gDriverInterfacePtr;
        return kAudioHardwareNoError;
    }
    *outInterface = NULL;
    return E_NOINTERFACE;
}

static ULONG STDMETHODCALLTYPE OB_AddRef(void *inDriver) {
    (void)inDriver;
    pthread_mutex_lock(&gStateMutex);
    uint32_t r = ++gRefCount;
    pthread_mutex_unlock(&gStateMutex);
    return r;
}

static ULONG STDMETHODCALLTYPE OB_Release(void *inDriver) {
    (void)inDriver;
    pthread_mutex_lock(&gStateMutex);
    uint32_t r = (gRefCount > 0) ? --gRefCount : 0;
    pthread_mutex_unlock(&gStateMutex);
    return r;
}

/* --- Basic Driver Operations --- */

static OSStatus OB_Initialize(AudioServerPlugInDriverRef inDriver, AudioServerPlugInHostRef inHost) {
    (void)inDriver;
    gHost = inHost;

    mach_timebase_info_data_t tb;
    mach_timebase_info(&tb);
    Float64 ticksPerSec = (Float64)tb.denom / (Float64)tb.numer * 1000000000.0;
    gHostTicksPerFrame = ticksPerSec / kSampleRate;

    RingClear();
    return kAudioHardwareNoError;
}

static OSStatus OB_CreateDevice(AudioServerPlugInDriverRef inDriver, CFDictionaryRef inDescription, const AudioServerPlugInClientInfo *inClientInfo, AudioObjectID *outDeviceObjectID) {
    (void)inDriver; (void)inDescription; (void)inClientInfo; (void)outDeviceObjectID;
    return kAudioHardwareUnsupportedOperationError;
}

static OSStatus OB_DestroyDevice(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID) {
    (void)inDriver; (void)inDeviceObjectID;
    return kAudioHardwareUnsupportedOperationError;
}

static OSStatus OB_AddDeviceClient(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, const AudioServerPlugInClientInfo *inClientInfo) {
    (void)inDriver; (void)inDeviceObjectID; (void)inClientInfo;
    return kAudioHardwareNoError;
}

static OSStatus OB_RemoveDeviceClient(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, const AudioServerPlugInClientInfo *inClientInfo) {
    (void)inDriver; (void)inDeviceObjectID; (void)inClientInfo;
    return kAudioHardwareNoError;
}

static OSStatus OB_PerformDeviceConfigurationChange(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt64 inChangeAction, void *inChangeInfo) {
    (void)inDriver; (void)inDeviceObjectID; (void)inChangeAction; (void)inChangeInfo;
    return kAudioHardwareNoError;
}

static OSStatus OB_AbortDeviceConfigurationChange(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt64 inChangeAction, void *inChangeInfo) {
    (void)inDriver; (void)inDeviceObjectID; (void)inChangeAction; (void)inChangeInfo;
    return kAudioHardwareNoError;
}

/* --- Property Helpers --- */

static AudioStreamBasicDescription MakeStreamASBD(void) {
    AudioStreamBasicDescription asbd;
    memset(&asbd, 0, sizeof(asbd));
    asbd.mSampleRate       = kSampleRate;
    asbd.mFormatID         = kAudioFormatLinearPCM;
    asbd.mFormatFlags      = kAudioFormatFlagIsFloat | kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked;
    asbd.mBytesPerPacket   = sizeof(float) * kChannels;
    asbd.mFramesPerPacket  = 1;
    asbd.mBytesPerFrame    = sizeof(float) * kChannels;
    asbd.mChannelsPerFrame = kChannels;
    asbd.mBitsPerChannel   = 32;
    return asbd;
}

static const AudioServerPlugInCustomPropertyInfo kCustomProps[] = {
    { kProp_PushAudio,   kAudioServerPlugInCustomPropertyDataTypeCFPropertyList, kAudioServerPlugInCustomPropertyDataTypeNone },
    { kProp_ClientCount, kAudioServerPlugInCustomPropertyDataTypeCFPropertyList, kAudioServerPlugInCustomPropertyDataTypeNone },
    { kProp_ClearBuffer, kAudioServerPlugInCustomPropertyDataTypeCFPropertyList, kAudioServerPlugInCustomPropertyDataTypeNone },
};

static Boolean OB_HasProperty(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID, pid_t inClientProcessID, const AudioObjectPropertyAddress *inAddress) {
    (void)inDriver; (void)inClientProcessID;
    if (!inAddress) return false;
    AudioObjectPropertySelector sel = inAddress->mSelector;

    if (inObjectID == kObjectID_PlugIn) {
        switch (sel) {
            case kAudioObjectPropertyBaseClass:
            case kAudioObjectPropertyClass:
            case kAudioObjectPropertyOwner:
            case kAudioObjectPropertyManufacturer:
            case kAudioObjectPropertyOwnedObjects:
            case kAudioPlugInPropertyDeviceList:
            case kAudioPlugInPropertyTranslateUIDToDevice:
            case kAudioPlugInPropertyResourceBundle:
                return true;
            default:
                return false;
        }
    }

    if (inObjectID == kObjectID_Device) {
        switch (sel) {
            case kAudioObjectPropertyBaseClass:
            case kAudioObjectPropertyClass:
            case kAudioObjectPropertyOwner:
            case kAudioObjectPropertyName:
            case kAudioObjectPropertyManufacturer:
            case kAudioObjectPropertyOwnedObjects:
            case kAudioObjectPropertyCustomPropertyInfoList:
            case kAudioDevicePropertyDeviceUID:
            case kAudioDevicePropertyModelUID:
            case kAudioDevicePropertyTransportType:
            case kAudioDevicePropertyRelatedDevices:
            case kAudioDevicePropertyClockDomain:
            case kAudioDevicePropertyDeviceIsAlive:
            case kAudioDevicePropertyDeviceIsRunning:
            case kAudioDevicePropertyDeviceCanBeDefaultDevice:
            case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
            case kAudioDevicePropertyLatency:
            case kAudioDevicePropertyStreams:
            case kAudioObjectPropertyControlList:
            case kAudioDevicePropertySafetyOffset:
            case kAudioDevicePropertyNominalSampleRate:
            case kAudioDevicePropertyAvailableNominalSampleRates:
            case kAudioDevicePropertyIsHidden:
            case kAudioDevicePropertyZeroTimeStampPeriod:
            case kAudioDevicePropertyPreferredChannelsForStereo:
            case kAudioDevicePropertyPreferredChannelLayout:
            case kProp_PushAudio:
            case kProp_ClientCount:
            case kProp_ClearBuffer:
                return true;
            default:
                return false;
        }
    }

    if (inObjectID == kObjectID_Stream_Input) {
        switch (sel) {
            case kAudioObjectPropertyBaseClass:
            case kAudioObjectPropertyClass:
            case kAudioObjectPropertyOwner:
            case kAudioStreamPropertyIsActive:
            case kAudioStreamPropertyDirection:
            case kAudioStreamPropertyTerminalType:
            case kAudioStreamPropertyStartingChannel:
            case kAudioStreamPropertyLatency:
            case kAudioStreamPropertyVirtualFormat:
            case kAudioStreamPropertyPhysicalFormat:
            case kAudioStreamPropertyAvailableVirtualFormats:
            case kAudioStreamPropertyAvailablePhysicalFormats:
                return true;
            default:
                return false;
        }
    }

    return false;
}

static OSStatus OB_IsPropertySettable(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID, pid_t inClientProcessID, const AudioObjectPropertyAddress *inAddress, Boolean *outIsSettable) {
    (void)inDriver; (void)inClientProcessID;
    if (!inAddress || !outIsSettable) return kAudioHardwareIllegalOperationError;
    *outIsSettable = false;
    if (inObjectID == kObjectID_Device) {
        if (inAddress->mSelector == kProp_PushAudio || inAddress->mSelector == kProp_ClearBuffer) {
            *outIsSettable = true;
        }
    }
    return kAudioHardwareNoError;
}

static OSStatus OB_GetPropertyDataSize(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID, pid_t inClientProcessID, const AudioObjectPropertyAddress *inAddress, UInt32 inQualifierDataSize, const void *inQualifierData, UInt32 *outDataSize) {
    (void)inDriver; (void)inClientProcessID; (void)inQualifierDataSize; (void)inQualifierData;
    if (!inAddress || !outDataSize) return kAudioHardwareIllegalOperationError;
    AudioObjectPropertySelector sel = inAddress->mSelector;
    AudioObjectPropertyScope scope = inAddress->mScope;

    if (inObjectID == kObjectID_PlugIn) {
        switch (sel) {
            case kAudioObjectPropertyBaseClass:
            case kAudioObjectPropertyClass:
                *outDataSize = sizeof(AudioClassID); return noErr;
            case kAudioObjectPropertyOwner:
            case kAudioPlugInPropertyTranslateUIDToDevice:
                *outDataSize = sizeof(AudioObjectID); return noErr;
            case kAudioObjectPropertyManufacturer:
            case kAudioPlugInPropertyResourceBundle:
                *outDataSize = sizeof(CFStringRef); return noErr;
            case kAudioObjectPropertyOwnedObjects:
            case kAudioPlugInPropertyDeviceList:
                *outDataSize = sizeof(AudioObjectID); return noErr;
            default:
                return kAudioHardwareUnknownPropertyError;
        }
    }

    if (inObjectID == kObjectID_Device) {
        switch (sel) {
            case kAudioObjectPropertyBaseClass:
            case kAudioObjectPropertyClass:
                *outDataSize = sizeof(AudioClassID); return noErr;
            case kAudioObjectPropertyOwner:
                *outDataSize = sizeof(AudioObjectID); return noErr;
            case kAudioObjectPropertyName:
            case kAudioObjectPropertyManufacturer:
            case kAudioDevicePropertyDeviceUID:
            case kAudioDevicePropertyModelUID:
                *outDataSize = sizeof(CFStringRef); return noErr;
            case kAudioObjectPropertyOwnedObjects:
            case kAudioDevicePropertyStreams:
                if (scope == kAudioObjectPropertyScopeOutput) {
                    *outDataSize = 0;
                } else {
                    *outDataSize = sizeof(AudioObjectID);
                }
                return noErr;
            case kAudioObjectPropertyControlList:
                *outDataSize = 0; return noErr;
            case kAudioObjectPropertyCustomPropertyInfoList:
                *outDataSize = sizeof(kCustomProps); return noErr;
            case kAudioDevicePropertyRelatedDevices:
                *outDataSize = sizeof(AudioObjectID); return noErr;
            case kAudioDevicePropertyTransportType:
            case kAudioDevicePropertyClockDomain:
            case kAudioDevicePropertyDeviceIsAlive:
            case kAudioDevicePropertyDeviceIsRunning:
            case kAudioDevicePropertyDeviceCanBeDefaultDevice:
            case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
            case kAudioDevicePropertyLatency:
            case kAudioDevicePropertySafetyOffset:
            case kAudioDevicePropertyIsHidden:
            case kAudioDevicePropertyZeroTimeStampPeriod:
                *outDataSize = sizeof(UInt32); return noErr;
            case kAudioDevicePropertyNominalSampleRate:
                *outDataSize = sizeof(Float64); return noErr;
            case kAudioDevicePropertyAvailableNominalSampleRates:
                *outDataSize = sizeof(AudioValueRange); return noErr;
            case kAudioDevicePropertyPreferredChannelsForStereo:
                *outDataSize = 2 * sizeof(UInt32); return noErr;
            case kAudioDevicePropertyPreferredChannelLayout:
                *outDataSize = offsetof(AudioChannelLayout, mChannelDescriptions) + sizeof(AudioChannelDescription);
                return noErr;
            case kProp_PushAudio:
            case kProp_ClientCount:
            case kProp_ClearBuffer:
                *outDataSize = sizeof(CFPropertyListRef); return noErr;
            default:
                return kAudioHardwareUnknownPropertyError;
        }
    }

    if (inObjectID == kObjectID_Stream_Input) {
        switch (sel) {
            case kAudioObjectPropertyBaseClass:
            case kAudioObjectPropertyClass:
                *outDataSize = sizeof(AudioClassID); return noErr;
            case kAudioObjectPropertyOwner:
                *outDataSize = sizeof(AudioObjectID); return noErr;
            case kAudioStreamPropertyIsActive:
            case kAudioStreamPropertyDirection:
            case kAudioStreamPropertyTerminalType:
            case kAudioStreamPropertyStartingChannel:
            case kAudioStreamPropertyLatency:
                *outDataSize = sizeof(UInt32); return noErr;
            case kAudioStreamPropertyVirtualFormat:
            case kAudioStreamPropertyPhysicalFormat:
                *outDataSize = sizeof(AudioStreamBasicDescription); return noErr;
            case kAudioStreamPropertyAvailableVirtualFormats:
            case kAudioStreamPropertyAvailablePhysicalFormats:
                *outDataSize = sizeof(AudioStreamRangedDescription); return noErr;
            default:
                return kAudioHardwareUnknownPropertyError;
        }
    }

    return kAudioHardwareBadObjectError;
}

static OSStatus OB_GetPropertyData(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID, pid_t inClientProcessID, const AudioObjectPropertyAddress *inAddress, UInt32 inQualifierDataSize, const void *inQualifierData, UInt32 inDataSize, UInt32 *outDataSize, void *outData) {
    (void)inDriver; (void)inClientProcessID;
    if (!inAddress || !outDataSize || !outData) return kAudioHardwareIllegalOperationError;
    AudioObjectPropertySelector sel = inAddress->mSelector;
    AudioObjectPropertyScope scope = inAddress->mScope;

    if (inObjectID == kObjectID_PlugIn) {
        switch (sel) {
            case kAudioObjectPropertyBaseClass:
                *(AudioClassID *)outData = kAudioObjectClassID; *outDataSize = sizeof(AudioClassID); return noErr;
            case kAudioObjectPropertyClass:
                *(AudioClassID *)outData = kAudioPlugInClassID; *outDataSize = sizeof(AudioClassID); return noErr;
            case kAudioObjectPropertyOwner:
                *(AudioObjectID *)outData = kAudioObjectUnknown; *outDataSize = sizeof(AudioObjectID); return noErr;
            case kAudioObjectPropertyManufacturer:
                *(CFStringRef *)outData = CFSTR(kDevice_Manufacturer); *outDataSize = sizeof(CFStringRef); return noErr;
            case kAudioPlugInPropertyResourceBundle:
                *(CFStringRef *)outData = CFSTR(""); *outDataSize = sizeof(CFStringRef); return noErr;
            case kAudioObjectPropertyOwnedObjects:
            case kAudioPlugInPropertyDeviceList:
                if (inDataSize >= sizeof(AudioObjectID)) {
                    *(AudioObjectID *)outData = kObjectID_Device;
                    *outDataSize = sizeof(AudioObjectID);
                } else {
                    *outDataSize = 0;
                }
                return noErr;
            case kAudioPlugInPropertyTranslateUIDToDevice:
                if (inQualifierDataSize == sizeof(CFStringRef) && inQualifierData) {
                    CFStringRef uid = *(const CFStringRef *)inQualifierData;
                    *(AudioObjectID *)outData = (uid && CFEqual(uid, CFSTR(kDevice_UID))) ? kObjectID_Device : kAudioObjectUnknown;
                } else {
                    *(AudioObjectID *)outData = kAudioObjectUnknown;
                }
                *outDataSize = sizeof(AudioObjectID);
                return noErr;
            default:
                return kAudioHardwareUnknownPropertyError;
        }
    }

    if (inObjectID == kObjectID_Device) {
        switch (sel) {
            case kAudioObjectPropertyBaseClass:
                *(AudioClassID *)outData = kAudioObjectClassID; *outDataSize = sizeof(AudioClassID); return noErr;
            case kAudioObjectPropertyClass:
                *(AudioClassID *)outData = kAudioDeviceClassID; *outDataSize = sizeof(AudioClassID); return noErr;
            case kAudioObjectPropertyOwner:
                *(AudioObjectID *)outData = kObjectID_PlugIn; *outDataSize = sizeof(AudioObjectID); return noErr;
            case kAudioObjectPropertyName:
                *(CFStringRef *)outData = CFSTR(kDevice_Name); *outDataSize = sizeof(CFStringRef); return noErr;
            case kAudioObjectPropertyManufacturer:
                *(CFStringRef *)outData = CFSTR(kDevice_Manufacturer); *outDataSize = sizeof(CFStringRef); return noErr;
            case kAudioDevicePropertyDeviceUID:
                *(CFStringRef *)outData = CFSTR(kDevice_UID); *outDataSize = sizeof(CFStringRef); return noErr;
            case kAudioDevicePropertyModelUID:
                *(CFStringRef *)outData = CFSTR(kDevice_ModelUID); *outDataSize = sizeof(CFStringRef); return noErr;
            case kAudioObjectPropertyOwnedObjects:
            case kAudioDevicePropertyStreams:
                if (scope == kAudioObjectPropertyScopeOutput) {
                    *outDataSize = 0;
                } else if (inDataSize >= sizeof(AudioObjectID)) {
                    *(AudioObjectID *)outData = kObjectID_Stream_Input;
                    *outDataSize = sizeof(AudioObjectID);
                } else {
                    *outDataSize = 0;
                }
                return noErr;
            case kAudioObjectPropertyControlList:
                *outDataSize = 0; return noErr;
            case kAudioObjectPropertyCustomPropertyInfoList: {
                UInt32 n = (inDataSize < sizeof(kCustomProps)) ? inDataSize : (UInt32)sizeof(kCustomProps);
                memcpy(outData, kCustomProps, n);
                *outDataSize = n;
                return noErr;
            }
            case kAudioDevicePropertyRelatedDevices:
                *(AudioObjectID *)outData = kObjectID_Device; *outDataSize = sizeof(AudioObjectID); return noErr;
            case kAudioDevicePropertyTransportType:
                *(UInt32 *)outData = kAudioDeviceTransportTypeVirtual; *outDataSize = sizeof(UInt32); return noErr;
            case kAudioDevicePropertyClockDomain:
                *(UInt32 *)outData = 0; *outDataSize = sizeof(UInt32); return noErr;
            case kAudioDevicePropertyDeviceIsAlive:
                *(UInt32 *)outData = 1; *outDataSize = sizeof(UInt32); return noErr;
            case kAudioDevicePropertyDeviceIsRunning:
                pthread_mutex_lock(&gStateMutex);
                *(UInt32 *)outData = (gIOClientCount > 0) ? 1 : 0;
                pthread_mutex_unlock(&gStateMutex);
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioDevicePropertyDeviceCanBeDefaultDevice:
                *(UInt32 *)outData = (scope == kAudioObjectPropertyScopeOutput) ? 0 : 1;
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
                *(UInt32 *)outData = 0; *outDataSize = sizeof(UInt32); return noErr;
            case kAudioDevicePropertyLatency:
            case kAudioDevicePropertySafetyOffset:
            case kAudioDevicePropertyIsHidden:
                *(UInt32 *)outData = 0; *outDataSize = sizeof(UInt32); return noErr;
            case kAudioDevicePropertyZeroTimeStampPeriod:
                *(UInt32 *)outData = kClockPeriodFrames; *outDataSize = sizeof(UInt32); return noErr;
            case kAudioDevicePropertyNominalSampleRate:
                *(Float64 *)outData = kSampleRate; *outDataSize = sizeof(Float64); return noErr;
            case kAudioDevicePropertyAvailableNominalSampleRates: {
                AudioValueRange r = { kSampleRate, kSampleRate };
                *(AudioValueRange *)outData = r;
                *outDataSize = sizeof(AudioValueRange);
                return noErr;
            }
            case kAudioDevicePropertyPreferredChannelsForStereo: {
                UInt32 *ch = (UInt32 *)outData;
                ch[0] = 1; ch[1] = 1;
                *outDataSize = 2 * sizeof(UInt32);
                return noErr;
            }
            case kAudioDevicePropertyPreferredChannelLayout: {
                AudioChannelLayout *l = (AudioChannelLayout *)outData;
                memset(l, 0, offsetof(AudioChannelLayout, mChannelDescriptions) + sizeof(AudioChannelDescription));
                l->mChannelLayoutTag = kAudioChannelLayoutTag_UseChannelDescriptions;
                l->mNumberChannelDescriptions = 1;
                l->mChannelDescriptions[0].mChannelLabel = kAudioChannelLabel_Mono;
                *outDataSize = offsetof(AudioChannelLayout, mChannelDescriptions) + sizeof(AudioChannelDescription);
                return noErr;
            }
            case kProp_ClientCount: {
                pthread_mutex_lock(&gStateMutex);
                SInt32 cnt = (SInt32)gIOClientCount;
                pthread_mutex_unlock(&gStateMutex);
                *(CFPropertyListRef *)outData = CFNumberCreate(NULL, kCFNumberSInt32Type, &cnt);
                *outDataSize = sizeof(CFPropertyListRef);
                return noErr;
            }
            case kProp_PushAudio:
            case kProp_ClearBuffer: {
                SInt32 zero = 0;
                *(CFPropertyListRef *)outData = CFNumberCreate(NULL, kCFNumberSInt32Type, &zero);
                *outDataSize = sizeof(CFPropertyListRef);
                return noErr;
            }
            default:
                return kAudioHardwareUnknownPropertyError;
        }
    }

    if (inObjectID == kObjectID_Stream_Input) {
        switch (sel) {
            case kAudioObjectPropertyBaseClass:
                *(AudioClassID *)outData = kAudioObjectClassID; *outDataSize = sizeof(AudioClassID); return noErr;
            case kAudioObjectPropertyClass:
                *(AudioClassID *)outData = kAudioStreamClassID; *outDataSize = sizeof(AudioClassID); return noErr;
            case kAudioObjectPropertyOwner:
                *(AudioObjectID *)outData = kObjectID_Device; *outDataSize = sizeof(AudioObjectID); return noErr;
            case kAudioStreamPropertyIsActive:
                *(UInt32 *)outData = 1; *outDataSize = sizeof(UInt32); return noErr;
            case kAudioStreamPropertyDirection:
                *(UInt32 *)outData = 1; /* 1 = input */ *outDataSize = sizeof(UInt32); return noErr;
            case kAudioStreamPropertyTerminalType:
                *(UInt32 *)outData = kAudioStreamTerminalTypeMicrophone; *outDataSize = sizeof(UInt32); return noErr;
            case kAudioStreamPropertyStartingChannel:
                *(UInt32 *)outData = 1; *outDataSize = sizeof(UInt32); return noErr;
            case kAudioStreamPropertyLatency:
                *(UInt32 *)outData = 0; *outDataSize = sizeof(UInt32); return noErr;
            case kAudioStreamPropertyVirtualFormat:
            case kAudioStreamPropertyPhysicalFormat:
                *(AudioStreamBasicDescription *)outData = MakeStreamASBD();
                *outDataSize = sizeof(AudioStreamBasicDescription);
                return noErr;
            case kAudioStreamPropertyAvailableVirtualFormats:
            case kAudioStreamPropertyAvailablePhysicalFormats: {
                AudioStreamRangedDescription rd;
                rd.mFormat = MakeStreamASBD();
                rd.mSampleRateRange.mMinimum = kSampleRate;
                rd.mSampleRateRange.mMaximum = kSampleRate;
                *(AudioStreamRangedDescription *)outData = rd;
                *outDataSize = sizeof(AudioStreamRangedDescription);
                return noErr;
            }
            default:
                return kAudioHardwareUnknownPropertyError;
        }
    }

    return kAudioHardwareBadObjectError;
}

static OSStatus OB_SetPropertyData(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID, pid_t inClientProcessID, const AudioObjectPropertyAddress *inAddress, UInt32 inQualifierDataSize, const void *inQualifierData, UInt32 inDataSize, const void *inData) {
    (void)inDriver; (void)inClientProcessID; (void)inQualifierDataSize; (void)inQualifierData;
    if (!inAddress || !inData) return kAudioHardwareIllegalOperationError;

    if (inObjectID == kObjectID_Device && inAddress->mSelector == kProp_PushAudio) {
        if (inDataSize != sizeof(CFPropertyListRef)) return kAudioHardwareBadPropertySizeError;
        CFPropertyListRef plist = *(const CFPropertyListRef *)inData;
        if (plist && CFGetTypeID(plist) == CFDataGetTypeID()) {
            CFDataRef data = (CFDataRef)plist;
            CFIndex byteLen = CFDataGetLength(data);
            if (byteLen >= (CFIndex)sizeof(float)) {
                RingPush((const float *)CFDataGetBytePtr(data), (size_t)byteLen / sizeof(float));
            }
        }
        return noErr;
    }

    if (inObjectID == kObjectID_Device && inAddress->mSelector == kProp_ClearBuffer) {
        RingClear();
        return noErr;
    }

    return kAudioHardwareUnsupportedOperationError;
}

/* --- IO Operations --- */

static OSStatus OB_StartIO(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt32 inClientID) {
    (void)inDriver; (void)inClientID;
    if (inDeviceObjectID != kObjectID_Device) return kAudioHardwareBadObjectError;

    Boolean becameActive = false;
    pthread_mutex_lock(&gStateMutex);
    if (gIOClientCount == 0) {
        gAnchorHostTime = mach_absolute_time();
        gClockSeed++;
        becameActive = true;
    }
    gIOClientCount++;
    pthread_mutex_unlock(&gStateMutex);

    if (becameActive && gHost) {
        AudioObjectPropertyAddress addrs[2] = {
            { kAudioDevicePropertyDeviceIsRunning, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain },
            { kProp_ClientCount, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain },
        };
        gHost->PropertiesChanged(gHost, kObjectID_Device, 2, addrs);
    }
    return noErr;
}

static OSStatus OB_StopIO(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt32 inClientID) {
    (void)inDriver; (void)inClientID;
    if (inDeviceObjectID != kObjectID_Device) return kAudioHardwareBadObjectError;

    Boolean becameIdle = false;
    pthread_mutex_lock(&gStateMutex);
    if (gIOClientCount > 0) {
        gIOClientCount--;
        if (gIOClientCount == 0) {
            becameIdle = true;
        }
    }
    pthread_mutex_unlock(&gStateMutex);

    if (becameIdle && gHost) {
        AudioObjectPropertyAddress addrs[2] = {
            { kAudioDevicePropertyDeviceIsRunning, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain },
            { kProp_ClientCount, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain },
        };
        gHost->PropertiesChanged(gHost, kObjectID_Device, 2, addrs);
    }
    return noErr;
}

static OSStatus OB_GetZeroTimeStamp(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt32 inClientID, Float64 *outSampleTime, UInt64 *outHostTime, UInt64 *outSeed) {
    (void)inDriver; (void)inClientID;
    if (inDeviceObjectID != kObjectID_Device) return kAudioHardwareBadObjectError;

    uint64_t now = mach_absolute_time();
    Float64 ticksPerPeriod = gHostTicksPerFrame * (Float64)kClockPeriodFrames;
    uint64_t elapsed = (now >= gAnchorHostTime) ? (now - gAnchorHostTime) : 0;
    uint64_t periods = (uint64_t)((Float64)elapsed / ticksPerPeriod);

    *outSampleTime = (Float64)(periods * kClockPeriodFrames);
    *outHostTime   = gAnchorHostTime + (uint64_t)((Float64)periods * ticksPerPeriod);
    *outSeed       = gClockSeed;
    return noErr;
}

static OSStatus OB_WillDoIOOperation(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt32 inClientID, UInt32 inOperationID, Boolean *outWillDo, Boolean *outWillDoInPlace) {
    (void)inDriver; (void)inDeviceObjectID; (void)inClientID;
    *outWillDo = (inOperationID == kAudioServerPlugInIOOperationReadInput);
    *outWillDoInPlace = true;
    return noErr;
}

static OSStatus OB_BeginIOOperation(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt32 inClientID, UInt32 inOperationID, UInt32 inIOBufferFrameSize, const AudioServerPlugInIOCycleInfo *inIOCycleInfo) {
    (void)inDriver; (void)inDeviceObjectID; (void)inClientID; (void)inOperationID; (void)inIOBufferFrameSize; (void)inIOCycleInfo;
    return noErr;
}

static OSStatus OB_DoIOOperation(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, AudioObjectID inStreamObjectID, UInt32 inClientID, UInt32 inOperationID, UInt32 inIOBufferFrameSize, const AudioServerPlugInIOCycleInfo *inIOCycleInfo, void *ioMainBuffer, void *ioSecondaryBuffer) {
    (void)inDriver; (void)inDeviceObjectID; (void)inStreamObjectID; (void)inClientID; (void)inIOCycleInfo; (void)ioSecondaryBuffer;
    if (inOperationID == kAudioServerPlugInIOOperationReadInput && ioMainBuffer) {
        RingPop((float *)ioMainBuffer, inIOBufferFrameSize);
    }
    return noErr;
}

static OSStatus OB_EndIOOperation(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt32 inClientID, UInt32 inOperationID, UInt32 inIOBufferFrameSize, const AudioServerPlugInIOCycleInfo *inIOCycleInfo) {
    (void)inDriver; (void)inDeviceObjectID; (void)inClientID; (void)inOperationID; (void)inIOBufferFrameSize; (void)inIOCycleInfo;
    return noErr;
}

/* --- Driver Interface Table & Factory --- */

static AudioServerPlugInDriverInterface gDriverInterface = {
    NULL,
    OB_QueryInterface,
    OB_AddRef,
    OB_Release,
    OB_Initialize,
    OB_CreateDevice,
    OB_DestroyDevice,
    OB_AddDeviceClient,
    OB_RemoveDeviceClient,
    OB_PerformDeviceConfigurationChange,
    OB_AbortDeviceConfigurationChange,
    OB_HasProperty,
    OB_IsPropertySettable,
    OB_GetPropertyDataSize,
    OB_GetPropertyData,
    OB_SetPropertyData,
    OB_StartIO,
    OB_StopIO,
    OB_GetZeroTimeStamp,
    OB_WillDoIOOperation,
    OB_BeginIOOperation,
    OB_DoIOOperation,
    OB_EndIOOperation,
};

__attribute__((visibility("default")))
void *OpenBandMicFactory(CFAllocatorRef inAllocator, CFUUIDRef inRequestedTypeUUID) {
    (void)inAllocator;
    if (CFEqual(inRequestedTypeUUID, kAudioServerPlugInTypeUUID)) {
        return &gDriverInterfacePtr;
    }
    return NULL;
}
