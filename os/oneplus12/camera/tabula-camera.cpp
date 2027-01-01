// tabula-camera: takes pictures from the phone's cameras through Android's camera service, which runs
// beside it in the Android corner. It speaks the stable interface of that service (camera provider and
// device, version 2) and never uses the flash.
//
//   tabula-camera list                       the cameras: name, side, sizes
//   tabula-camera buffer WIDTHxHEIGHT        only ask Android's graphics service for one picture buffer
//   tabula-camera frames NAME WIDTHxHEIGHT COUNT [FILE]
//                                            take COUNT frames, say what they hold, keep the last in FILE
//   tabula-camera stream NAME WIDTHxHEIGHT   write frames (NV12, tightly packed) to the standard output
//                                            until that closes, a line "quit" arrives on the input, or a
//                                            signal asks to stop; the end of the input alone means nothing
//   tabula-camera serve                      stay with Android's camera service and take one request after
//                                            the other from the input, each in a line:
//                                              stream NAME WIDTHxHEIGHT PIPE   write frames to the pipe at
//                                                                              this path until its reader leaves
//                                            until the input ends, a line "quit" arrives, or a signal asks to
//                                            stop. The output gets a line "ready" when Android's camera service
//                                            has answered, and a line "off N" for each request when its camera
//                                            is closed again: N is 0 if all went well.
//
// Android's camera service needs some seconds to start, and it ends itself when its caller goes away.
// So a camera after another one, or the same one again, is quick only for a caller that stays: "serve".
#include <aidl/android/hardware/camera/device/BnCameraDeviceCallback.h>
#include <aidl/android/hardware/camera/device/ICameraDevice.h>
#include <aidl/android/hardware/camera/device/ICameraDeviceSession.h>
#include <aidl/android/hardware/camera/provider/BnCameraProviderCallback.h>
#include <aidl/android/hardware/camera/provider/ICameraProvider.h>
#include <android/binder_ibinder.h>
#include <android/hardware_buffer.h>
#include <system/camera_metadata_tags.h>

#include <algorithm>
#include <cerrno>
#include <cinttypes>
#include <csignal>
#include <cmath>
#include <condition_variable>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <fcntl.h>
#include <map>
#include <mutex>
#include <poll.h>
#include <string>
#include <sys/stat.h>
#include <thread>
#include <unistd.h>
#include <vector>

using namespace aidl::android::hardware::camera::device;
using namespace aidl::android::hardware::camera::provider;
using aidl::android::hardware::camera::common::CameraDeviceStatus;
using aidl::android::hardware::camera::common::TorchModeStatus;
using aidl::android::hardware::camera::metadata::RequestAvailableDynamicRangeProfilesMap;
using aidl::android::hardware::camera::metadata::ScalerAvailableStreamUseCases;
using aidl::android::hardware::camera::metadata::SensorPixelMode;
using aidl::android::hardware::common::NativeHandle;
using aidl::android::hardware::graphics::common::BufferUsage;
using aidl::android::hardware::graphics::common::Dataspace;
using aidl::android::hardware::graphics::common::PixelFormat;

// Parts of Android's platform libraries that its NDK headers leave out.
extern "C" {
struct native_handle { int version, numFds, numInts, data[0]; };
AIBinder *AServiceManager_waitForService(const char *name);
AIBinder *AServiceManager_checkService(const char *name);
bool ABinderProcess_setThreadPoolMaxThreadCount(uint32_t count);
void ABinderProcess_startThreadPool(void);
const native_handle *AHardwareBuffer_getNativeHandle(const AHardwareBuffer *buffer);
}

static const char SERVICE[] = "android.hardware.camera.provider.ICameraProvider/vendor_qti/0";

// Set when we are asked to stop: the camera is then closed in the normal way, which switches it off.
static volatile sig_atomic_t leave;
static void stop(int) { leave = 1; }

static void say(const char *format, ...) __attribute__((format(printf, 1, 2)));
static void say(const char *format, ...)
{
    va_list more;
    va_start(more, format);
    vfprintf(stderr, format, more);
    va_end(more);
    fputc('\n', stderr);
}

// The lines that come on the standard input.
struct Input {
    std::string kept;
    bool ended = false;

    // 1 with the next line, 0 if none has come within so many milliseconds, -1 when the input has ended.
    int line(std::string &found, int milliseconds)
    {
        for (;;) {
            size_t end = kept.find('\n');
            if (end != std::string::npos) {
                found = kept.substr(0, end);
                kept.erase(0, end + 1);
                return 1;
            }
            if (ended) return -1;
            struct pollfd in = {0, POLLIN, 0};
            char text[256];
            if (poll(&in, 1, milliseconds) <= 0) return 0;
            ssize_t length = read(0, text, sizeof text);
            if (length < 0 && errno == EINTR) return 0;
            if (length <= 0) {
                ended = true;
                continue;
            }
            // Nothing that we are asked for is nearly this long.
            if (kept.size() > 4096) kept.clear();
            kept.append(text, length);
            milliseconds = 0;
        }
    }
};

// Whether the reader of a pipe has left. A stream then need not wait for its next picture to find that out.
static bool reader_left(int pipe)
{
    struct pollfd about = {pipe, 0, 0};
    return poll(&about, 1, 0) > 0 && (about.revents & POLLERR);
}

// --- camera metadata: a flat list of entries (system/media/camera/include/system/camera_metadata.h)
enum : uint32_t {
    LENS_FACING = ANDROID_LENS_FACING, SENSOR_ORIENTATION = ANDROID_SENSOR_ORIENTATION,
    STREAM_CONFIGURATIONS = ANDROID_SCALER_AVAILABLE_STREAM_CONFIGURATIONS,
    BUFFER_MANAGEMENT = ANDROID_INFO_SUPPORTED_BUFFER_MANAGEMENT_VERSION,
    PIXEL_ARRAY_SIZE = ANDROID_SENSOR_INFO_PIXEL_ARRAY_SIZE,
    FLASH = ANDROID_FLASH_INFO_AVAILABLE, STABILIZER = ANDROID_LENS_INFO_AVAILABLE_OPTICAL_STABILIZATION,
    NEAREST_FOCUS = ANDROID_LENS_INFO_MINIMUM_FOCUS_DISTANCE, FOCAL_LENGTHS = ANDROID_LENS_INFO_AVAILABLE_FOCAL_LENGTHS,
    CAPABILITIES = ANDROID_REQUEST_AVAILABLE_CAPABILITIES, LENSES = ANDROID_LOGICAL_MULTI_CAMERA_PHYSICAL_IDS,
    FLASH_MODE = ANDROID_FLASH_MODE, EXPOSURE_MODE = ANDROID_CONTROL_AE_MODE,
};

struct Entry { const uint8_t *data = nullptr; uint32_t count = 0; uint8_t type = 0; };

static Entry find(const std::vector<uint8_t> &metadata, uint32_t tag)
{
    static const uint32_t size_of[] = {1, 4, 4, 8, 8, 8};  // byte, int32, float, int64, double, rational
    Entry none;
    if (metadata.size() < 40) return none;
    auto word = [&](size_t at) { uint32_t value; memcpy(&value, metadata.data() + at, 4); return value; };
    uint32_t count = word(12), entries = word(20), data = word(32);
    for (uint32_t i = 0; i < count; i++) {
        size_t at = entries + 16 * (size_t)i;
        if (at + 16 > metadata.size()) break;
        if (word(at) != tag) continue;
        Entry found;
        found.count = word(at + 4);
        found.type = metadata[at + 12];
        if (found.type > 5) return none;
        size_t bytes = (size_t)found.count * size_of[found.type];
        size_t from = bytes <= 4 ? at + 8 : (size_t)data + word(at + 8);
        if (from + bytes > metadata.size()) return none;
        found.data = metadata.data() + from;
        return found;
    }
    return none;
}

static int32_t number(const Entry &entry, uint32_t place)
{
    int32_t value = 0;
    if (entry.data && entry.type == 1 && place < entry.count) memcpy(&value, entry.data + 4 * place, 4);
    return value;
}

static float fraction(const Entry &entry, uint32_t place)
{
    float value = 0;
    if (entry.data && entry.type == 2 && place < entry.count) memcpy(&value, entry.data + 4 * place, 4);
    return value;
}

static bool holds(const Entry &entry, uint8_t wanted)
{
    for (uint32_t i = 0; entry.data && entry.type == 0 && i < entry.count; i++)
        if (entry.data[i] == wanted) return true;
    return false;
}

// A list without entries. Android's own camera client sends one where it has nothing to say, never nothing at all.
static std::vector<uint8_t> no_entries()
{
    std::vector<uint8_t> list(48, 0);
    auto put = [&](size_t at, uint32_t value) { memcpy(list.data() + at, &value, 4); };
    put(0, 48);    // size
    put(4, 1);     // version
    put(20, 48);   // where entries would start
    put(32, 48);   // where their data would start
    memset(list.data() + 40, 0xff, 8);  // no vendor
    return list;
}

// The flash stays off: a request may neither switch it on nor leave the choice to the exposure control.
// Says whether the settings are safe to send.
static bool without_flash(std::vector<uint8_t> &settings)
{
    Entry flash = find(settings, FLASH_MODE), exposure = find(settings, EXPOSURE_MODE);
    if (flash.data && flash.type == 0 && flash.count == 1 && flash.data[0] != ANDROID_FLASH_MODE_OFF)
        const_cast<uint8_t *>(flash.data)[0] = ANDROID_FLASH_MODE_OFF;
    if (exposure.data && exposure.type == 0 && exposure.count == 1 && exposure.data[0] != ANDROID_CONTROL_AE_MODE_OFF
            && exposure.data[0] != ANDROID_CONTROL_AE_MODE_ON)
        const_cast<uint8_t *>(exposure.data)[0] = ANDROID_CONTROL_AE_MODE_ON;
    flash = find(settings, FLASH_MODE);
    exposure = find(settings, EXPOSURE_MODE);
    bool off = (!flash.data || flash.data[0] == ANDROID_FLASH_MODE_OFF)
        && (!exposure.data || exposure.data[0] == ANDROID_CONTROL_AE_MODE_OFF
            || exposure.data[0] == ANDROID_CONTROL_AE_MODE_ON);
    say("camera: flash %s, exposure mode %d", !flash.data ? "not in the settings" : off ? "off" : "NOT OFF",
        exposure.data ? exposure.data[0] : -1);
    return off;
}

// --- the picture buffers, which Android's graphics service hands out
struct Buffer {
    AHardwareBuffer *memory = nullptr;
    int64_t id = 0;
    bool sent = false;  // whether the camera service knows its handle already
};

static NativeHandle handle_of(const Buffer &buffer)
{
    NativeHandle handle;
    const native_handle *native = AHardwareBuffer_getNativeHandle(buffer.memory);
    for (int i = 0; native && i < native->numFds; i++) handle.fds.emplace_back(dup(native->data[i]));
    for (int i = 0; native && i < native->numInts; i++) handle.ints.push_back(native->data[native->numFds + i]);
    return handle;
}

struct Frame {
    int width = 0, height = 0;
    std::vector<uint8_t> data;  // NV12: all brightness rows, then the rows of colour pairs
    int64_t time = 0;
};

// `why` tells a failure: the lock's answer, or 1000 plus the number of planes when there are too few.
static bool read_out(AHardwareBuffer *memory, int fence, Frame &frame, int &why)
{
    AHardwareBuffer_Desc about;
    AHardwareBuffer_Planes planes;
    AHardwareBuffer_describe(memory, &about);
    // The lock waits for the fence and closes it.
    why = AHardwareBuffer_lockPlanes(memory, AHARDWAREBUFFER_USAGE_CPU_READ_OFTEN, fence, nullptr, &planes);
    if (why) return false;
    bool good = planes.planeCount >= 3;
    if (!good) why = 1000 + (int)planes.planeCount;
    if (good) {
        int width = about.width, height = about.height;
        frame.width = width;
        frame.height = height;
        frame.data.resize((size_t)width * height * 3 / 2);
        uint8_t *to = frame.data.data();
        const AHardwareBuffer_Plane &y = planes.planes[0], &u = planes.planes[1], &v = planes.planes[2];
        for (int row = 0; row < height; row++)
            memcpy(to + (size_t)row * width, (const uint8_t *)y.data + (size_t)row * y.rowStride, width);
        to += (size_t)width * height;
        for (int row = 0; row < height / 2; row++) {
            const uint8_t *from_u = (const uint8_t *)u.data + (size_t)row * u.rowStride;
            const uint8_t *from_v = (const uint8_t *)v.data + (size_t)row * v.rowStride;
            if (u.pixelStride == 2 && from_v == from_u + 1) {
                memcpy(to, from_u, width);  // NV12 already
            } else {
                for (int column = 0; column < width / 2; column++) {
                    to[2 * column] = from_u[(size_t)column * u.pixelStride];
                    to[2 * column + 1] = from_v[(size_t)column * v.pixelStride];
                }
            }
            to += width;
        }
    }
    AHardwareBuffer_unlock(memory, nullptr);
    return good;
}

// --- what the camera service tells us
struct Session : public BnCameraDeviceCallback {
    std::mutex lock;
    std::condition_variable changed;
    std::map<int64_t, Buffer> buffers;
    std::deque<int64_t> idle;      // buffers that we hold
    std::deque<Frame> frames;      // finished pictures, oldest first
    std::map<int32_t, int64_t> shutter;
    int errors = 0, device_errors = 0;  // error notices since the last picture, and those that end the camera
    int answers = 0, not_ours = 0, failed = 0, unreadable = 0;  // buffers that came back, and those without a picture
    bool closing = false;          // we are stopping: requests that are still on their way come back as failed
    bool refused = false;          // the service has not taken a request
    int waiting = 0;               // requests that the service has not answered yet
    bool manages = false;          // the service asks for buffers itself

    ndk::ScopedAStatus notify(const std::vector<NotifyMsg> &messages) override
    {
        std::lock_guard<std::mutex> hold(lock);
        for (const NotifyMsg &message : messages) {
            if (message.getTag() == NotifyMsg::Tag::shutter) {
                const ShutterMsg &taken = message.get<NotifyMsg::Tag::shutter>();
                shutter[taken.frameNumber] = taken.timestamp;
                while (shutter.size() > 64) shutter.erase(shutter.begin());
            } else {
                const ErrorMsg &error = message.get<NotifyMsg::Tag::error>();
                if (closing && error.errorCode != ErrorCode::ERROR_DEVICE) continue;
                say("camera: error %d for frame %d", (int)error.errorCode, error.frameNumber);
                errors++;
                if (error.errorCode == ErrorCode::ERROR_DEVICE) device_errors++;
            }
        }
        changed.notify_all();
        return ndk::ScopedAStatus::ok();
    }

    ndk::ScopedAStatus processCaptureResult(const std::vector<CaptureResult> &results) override
    {
        for (const CaptureResult &result : results) {
            for (const StreamBuffer &done : result.outputBuffers) {
                std::unique_lock<std::mutex> hold(lock);
                auto found = buffers.find(done.bufferId);
                answers++;
                if (found == buffers.end()) {
                    // A request that failed before the service took a buffer for it: answered all the same.
                    if (!closing && ++not_ours <= 3)
                        say("camera: frame %d: an answer for buffer %lld, which is not one of ours (status %d)",
                            result.frameNumber, (long long)done.bufferId, (int)done.status);
                    waiting--;
                    changed.notify_all();
                    continue;
                }
                AHardwareBuffer *memory = found->second.memory;
                int64_t time = shutter.count(result.frameNumber) ? shutter[result.frameNumber] : 0;
                hold.unlock();
                int fence = done.releaseFence.fds.empty() ? -1 : dup(done.releaseFence.fds[0].get());
                Frame frame;
                int why = 0;
                frame.time = time;
                bool good = done.status == BufferStatus::OK && read_out(memory, fence, frame, why);
                if (done.status != BufferStatus::OK && fence >= 0) close(fence);
                hold.lock();
                if (done.status != BufferStatus::OK) {
                    if (!closing && ++failed <= 3)
                        say("camera: frame %d: its buffer came back with status %d", result.frameNumber,
                            (int)done.status);
                } else if (!good && ++unreadable <= 3) {
                    if (why >= 1000)
                        say("camera: frame %d: its buffer has %d planes, not three", result.frameNumber, why - 1000);
                    else
                        say("camera: frame %d: its buffer cannot be read (%d)", result.frameNumber, why);
                }
                if (good) {
                    frames.push_back(std::move(frame));
                    while (frames.size() > 2) frames.pop_front();  // a slow reader gets the newest
                }
                idle.push_back(done.bufferId);
                waiting--;
                changed.notify_all();
            }
        }
        return ndk::ScopedAStatus::ok();
    }

    ndk::ScopedAStatus requestStreamBuffers(const std::vector<BufferRequest> &requests,
                                            std::vector<StreamBufferRet> *given,
                                            BufferRequestStatus *status) override
    {
        std::lock_guard<std::mutex> hold(lock);
        bool all = true;
        for (const BufferRequest &request : requests) {
            StreamBufferRet answer;
            std::vector<StreamBuffer> handed;
            answer.streamId = request.streamId;
            for (int i = 0; i < request.numBuffersRequested && !idle.empty(); i++) {
                Buffer &buffer = buffers[idle.front()];
                idle.pop_front();
                StreamBuffer one;
                one.streamId = request.streamId;
                one.bufferId = buffer.id;
                if (!buffer.sent) one.buffer = handle_of(buffer);
                buffer.sent = true;
                one.status = BufferStatus::OK;
                handed.push_back(std::move(one));
            }
            if ((int)handed.size() < request.numBuffersRequested) all = false;
            if (handed.empty())
                answer.val.set<StreamBuffersVal::Tag::error>(StreamBufferRequestError::NO_BUFFER_AVAILABLE);
            else
                answer.val.set<StreamBuffersVal::Tag::buffers>(std::move(handed));
            given->push_back(std::move(answer));
        }
        *status = all ? BufferRequestStatus::OK : BufferRequestStatus::FAILED_PARTIAL;
        return ndk::ScopedAStatus::ok();
    }

    ndk::ScopedAStatus returnStreamBuffers(const std::vector<StreamBuffer> &back) override
    {
        std::lock_guard<std::mutex> hold(lock);
        for (const StreamBuffer &each : back) {
            if (buffers.count(each.bufferId)) idle.push_back(each.bufferId);
        }
        changed.notify_all();
        return ndk::ScopedAStatus::ok();
    }
};

struct Watcher : public BnCameraProviderCallback {
    ndk::ScopedAStatus cameraDeviceStatusChange(const std::string &name, CameraDeviceStatus status) override
    {
        say("camera %s: status %d", name.c_str(), (int)status);
        return ndk::ScopedAStatus::ok();
    }
    ndk::ScopedAStatus torchModeStatusChange(const std::string &, TorchModeStatus) override
    {
        return ndk::ScopedAStatus::ok();
    }
    ndk::ScopedAStatus physicalCameraDeviceStatusChange(const std::string &, const std::string &,
                                                        CameraDeviceStatus) override
    {
        return ndk::ScopedAStatus::ok();
    }
};

static bool good(const ndk::ScopedAStatus &status, const char *what)
{
    if (status.isOk()) return true;
    say("camera: %s failed: %s", what, status.getDescription().c_str());
    return false;
}

static std::shared_ptr<ICameraProvider> provider()
{
    ABinderProcess_setThreadPoolMaxThreadCount(4);
    ABinderProcess_startThreadPool();
    const char *patience = getenv("CAMERA_WAIT");
    int seconds = patience ? atoi(patience) : 20;
    AIBinder *raw = nullptr;
    for (int tenth = 0; !raw && !leave && tenth < seconds * 10; tenth++) {
        raw = AServiceManager_checkService(SERVICE);
        if (!raw) usleep(100000);
    }
    ndk::SpAIBinder binder(raw);
    std::shared_ptr<ICameraProvider> found = ICameraProvider::fromBinder(binder);
    if (!found && leave) say("camera: asked to stop before Android's camera service appeared.");
    else if (!found) say("camera: Android's camera service did not appear within %d seconds.", seconds);
    return found;
}

// Android's camera service, which has been told whom to tell what changes. Nothing, with the reason said, if
// it does not come.
static std::shared_ptr<ICameraProvider> service_with_watcher()
{
    std::shared_ptr<ICameraProvider> service = provider();
    if (service && !good(service->setCallback(ndk::SharedRefBase::make<Watcher>()), "setCallback")) service = nullptr;
    return service;
}

static int list(void)
{
    std::shared_ptr<ICameraProvider> service = service_with_watcher();
    std::vector<std::string> names;
    if (!service) return 1;
    if (!good(service->getCameraIdList(&names), "getCameraIdList")) return 1;
    printf("cameras: %zu\n", names.size());
    for (const std::string &name : names) {
        std::shared_ptr<ICameraDevice> device;
        CameraMetadata about;
        if (!good(service->getCameraDeviceInterface(name, &device), name.c_str()) || !device) continue;
        if (!good(device->getCameraCharacteristics(&about), "getCameraCharacteristics")) continue;
        Entry facing = find(about.metadata, LENS_FACING), sizes = find(about.metadata, STREAM_CONFIGURATIONS);
        Entry pixels = find(about.metadata, PIXEL_ARRAY_SIZE);
        printf("%s: %s, turned %d, sensor %dx%d, buffers by %s\n", name.c_str(),
               !facing.data ? "?" : facing.data[0] == 0 ? "front" : facing.data[0] == 1 ? "back" : "external",
               number(find(about.metadata, SENSOR_ORIENTATION), 0), number(pixels, 0), number(pixels, 1),
               find(about.metadata, BUFFER_MANAGEMENT).data ? "the service" : "us");
        // What opening this camera moves or powers besides the sensor.
        Entry lenses = find(about.metadata, LENSES);
        std::string made_of;
        for (uint32_t i = 0; lenses.data && lenses.type == 0 && i < lenses.count; i++)
            made_of += lenses.data[i] ? (char)lenses.data[i] : ' ';
        printf("  lens %.2f mm, focus %s, stabilizer %s, flash %s%s%s\n",
               fraction(find(about.metadata, FOCAL_LENGTHS), 0),
               fraction(find(about.metadata, NEAREST_FOCUS), 0) > 0 ? "motor" : "fixed",
               holds(find(about.metadata, STABILIZER), 1) ? "yes" : "no",
               holds(find(about.metadata, FLASH), 1) ? "yes" : "no",
               holds(find(about.metadata, CAPABILITIES), ANDROID_REQUEST_AVAILABLE_CAPABILITIES_LOGICAL_MULTI_CAMERA)
                   ? ", several sensors: " : "",
               made_of.c_str());
        std::string yuv, jpeg;
        for (uint32_t i = 0; i + 3 < sizes.count; i += 4) {
            if (number(sizes, i + 3) != 0) continue;  // an input
            char text[32];
            snprintf(text, sizeof text, " %dx%d", number(sizes, i + 1), number(sizes, i + 2));
            if (number(sizes, i) == 0x23) yuv += text;
            if (number(sizes, i) == 0x21) jpeg += text;
        }
        printf("  frames:%s\n  photos:%s\n", yuv.c_str(), jpeg.c_str());
    }
    return 0;
}

// Asks Android's graphics service for one picture buffer, without any camera: a first check of the corner.
static int buffer(int width, int height)
{
    AHardwareBuffer_Desc shape = {};
    AHardwareBuffer *memory = nullptr;
    AHardwareBuffer_Planes planes;
    shape.width = width;
    shape.height = height;
    shape.layers = 1;
    shape.format = AHARDWAREBUFFER_FORMAT_Y8Cb8Cr8_420;
    shape.usage = AHARDWAREBUFFER_USAGE_CPU_READ_OFTEN | AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN
        | 0x20000 /* camera output */;
    int result = AHardwareBuffer_allocate(&shape, &memory);
    if (result || !memory) {
        printf("buffer: none (%d)\n", result);
        return 1;
    }
    const native_handle *native = AHardwareBuffer_getNativeHandle(memory);
    printf("buffer: %dx%d, handle with %d files and %d numbers\n", width, height, native ? native->numFds : -1,
           native ? native->numInts : -1);
    result = AHardwareBuffer_lockPlanes(memory, AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN, -1, nullptr, &planes);
    if (!result) {
        for (uint32_t i = 0; i < planes.planeCount; i++)
            printf("  plane %u: step %u, row %u\n", i, planes.planes[i].pixelStride, planes.planes[i].rowStride);
        memset(planes.planes[0].data, 0x80, (size_t)planes.planes[0].rowStride * height);
        AHardwareBuffer_unlock(memory, nullptr);
    } else {
        printf("buffer: cannot be read (%d)\n", result);
    }
    AHardwareBuffer_release(memory);
    return result ? 1 : 0;
}

// Keeps the service busy with as many requests as it may hold, until the session closes. This is a thread of its
// own, because Android's camera service takes each request at the pace of its frames: a picture that has come would
// wait behind that call for the next one, and then two would go out at once.
static void keep_asking(ICameraDeviceSession &session, Session &ours, const CameraMetadata &settings, int most)
{
    for (int number = 0;; number++) {
        std::vector<CaptureRequest> requests(1);
        StreamBuffer out;
        requests[0].frameNumber = number;
        if (number == 0) requests[0].settings = settings;  // later requests repeat them
        requests[0].inputBuffer.streamId = -1;
        out.streamId = 0;
        out.status = BufferStatus::OK;
        std::unique_lock<std::mutex> hold(ours.lock);
        ours.changed.wait(hold, [&] {
            return ours.closing || (ours.waiting < most && (ours.manages || !ours.idle.empty()));
        });
        if (ours.closing) return;
        if (!ours.manages) {
            Buffer &buffer = ours.buffers[ours.idle.front()];
            ours.idle.pop_front();
            out.bufferId = buffer.id;
            if (!buffer.sent) out.buffer = handle_of(buffer);
            buffer.sent = true;
        }
        requests[0].outputBuffers.push_back(std::move(out));
        ours.waiting++;
        hold.unlock();
        int32_t taken = 0;
        if (good(session.processCaptureRequest(requests, {}, &taken), "processCaptureRequest") && taken == 1) continue;
        hold.lock();
        ours.refused = true;
        ours.changed.notify_all();
        return;
    }
}

// How many milliseconds ago a picture was taken. The camera's times count from the phone's start, as this clock does.
static double age_of(const Frame &frame)
{
    struct timespec now;
    clock_gettime(CLOCK_BOOTTIME, &now);
    return now.tv_sec * 1e3 + (now.tv_nsec - frame.time) / 1e6;
}

// Opens one camera and takes its pictures: COUNT of them, of which it says what they hold, or with no count as
// many as come, each written to `out`, until the reader there leaves or we are asked to stop. Closes the camera
// again. `serving` says that the input is the one of "serve", whose end is the end of all.
static int run(const std::shared_ptr<ICameraProvider> &service, const std::string &name, int width, int height,
               int count, const char *file, int out, Input &input, bool serving)
{
    std::shared_ptr<ICameraDevice> device;
    std::shared_ptr<ICameraDeviceSession> session;
    std::shared_ptr<Session> ours = ndk::SharedRefBase::make<Session>();
    CameraMetadata about, settings;
    std::vector<HalStream> answer;
    std::thread asking;
    if (!service) return 1;
    // A reader that has left already, as when the user went on at once: no camera is switched on for it.
    if (count <= 0 && reader_left(out)) return 0;
    if (!good(service->getCameraDeviceInterface(name, &device), "getCameraDeviceInterface") || !device) return 1;
    if (!good(device->getCameraCharacteristics(&about), "getCameraCharacteristics")) return 1;
    ours->manages = find(about.metadata, BUFFER_MANAGEMENT).data != nullptr;
    if (!good(device->open(ours, &session), "open") || !session) return 1;
    int result = 1;
    do {
        if (!good(session->constructDefaultRequestSettings(RequestTemplate::PREVIEW, &settings),
                  "the preview settings")) break;
        if (!without_flash(settings.metadata)) break;
        StreamConfiguration wanted;
        Stream stream;
        stream.id = 0;
        stream.streamType = StreamType::OUTPUT;
        stream.width = width;
        stream.height = height;
        stream.format = PixelFormat::YCBCR_420_888;
        stream.usage = BufferUsage::CPU_READ_OFTEN;
        stream.dataSpace = Dataspace::JFIF;
        stream.rotation = StreamRotation::ROTATION_0;
        stream.groupId = -1;
        stream.sensorPixelModesUsed = {SensorPixelMode::ANDROID_SENSOR_PIXEL_MODE_DEFAULT};
        stream.dynamicRangeProfile =
            RequestAvailableDynamicRangeProfilesMap::ANDROID_REQUEST_AVAILABLE_DYNAMIC_RANGE_PROFILES_MAP_STANDARD;
        stream.useCase = ScalerAvailableStreamUseCases::ANDROID_SCALER_AVAILABLE_STREAM_USE_CASES_DEFAULT;
        stream.colorSpace = -1;
        wanted.streams.push_back(stream);
        wanted.operationMode = StreamConfigurationMode::NORMAL_MODE;
        wanted.sessionParams.metadata = no_entries();
        wanted.streamConfigCounter = 1;
        if (!good(session->configureStreams(wanted, &answer), "configureStreams") || answer.empty()) break;
        int most = answer[0].maxBuffers > 0 ? answer[0].maxBuffers : 4;
        say("camera: %dx%d, format %#x, up to %d buffers, buffers by %s", width, height, (int)answer[0].overrideFormat,
            most, ours->manages ? "the service" : "us");
        AHardwareBuffer_Desc shape = {};
        shape.width = width;
        shape.height = height;
        shape.layers = 1;
        shape.format = AHARDWAREBUFFER_FORMAT_Y8Cb8Cr8_420;
        shape.usage = (uint64_t)answer[0].producerUsage | AHARDWAREBUFFER_USAGE_CPU_READ_OFTEN;
        bool have = true;
        for (int i = 1; i <= most + 2 && have; i++) {
            Buffer buffer;
            buffer.id = i;
            if (AHardwareBuffer_allocate(&shape, &buffer.memory)) {
                say("camera: no picture buffer (usage %#" PRIx64 ")", shape.usage);
                have = false;
                break;
            }
            ours->buffers[i] = buffer;
            ours->idle.push_back(i);
        }
        if (!have) break;

        int got = 0, dated = 0;
        double ages = 0, oldest = 0;  // of the pictures that say when they were taken
        auto latest = std::chrono::steady_clock::now();  // when the last picture came, or when we began
        double sum = 0, squares = 0;
        int64_t first = 0, last = 0;
        Frame kept;
        result = 0;
        bool listening = true, over = false;
        asking = std::thread(keep_asking, std::ref(*session), std::ref(*ours), std::cref(settings), most);
        while (!leave && !over && (count <= 0 || got < count)) {
            std::unique_lock<std::mutex> hold(ours->lock);
            // A stream has no time limit, and a request may fail now and then: only errors with no picture
            // between them count against it.
            if (ours->device_errors || ours->errors > 30) {
                say("camera: giving up after %d errors without a picture in between", ours->errors);
                result = 1;
                break;
            }
            if (ours->refused) {
                result = 1;
                break;
            }
            if (ours->frames.empty() && std::chrono::steady_clock::now() - latest > std::chrono::seconds(10)) {
                say("camera: no picture for ten seconds (buffers that came back: %d; not ours %d, failed %d, "
                    "unreadable %d)", ours->answers, ours->not_ours, ours->failed, ours->unreadable);
                result = 1;
                break;
            }
            if (ours->frames.empty()) {
                ours->changed.wait_for(hold, std::chrono::seconds(1));
                if (count <= 0 && reader_left(out)) over = true;
                continue;
            }
            latest = std::chrono::steady_clock::now();
            Frame frame = std::move(ours->frames.front());
            ours->frames.pop_front();
            ours->errors = 0;
            hold.unlock();
            got++;
            if (!first) first = frame.time;
            last = frame.time;
            if (frame.time) {
                double age = age_of(frame);
                ages += age;
                oldest = std::max(oldest, age);
                dated++;
            }
            if (count > 0) {
                // What the brightness of every 16th point says about the picture.
                double total = 0, squared = 0;
                size_t points = 0;
                for (size_t at = 0; at < (size_t)frame.width * frame.height; at += 16, points++) {
                    total += frame.data[at];
                    squared += (double)frame.data[at] * frame.data[at];
                }
                double mean = total / points;
                sum = mean;
                squares = sqrt(squared / points - mean * mean);
                if (got <= 3 || got == count) say("frame %d: brightness %.1f, spread %.1f", got, sum, squares);
                kept = std::move(frame);
            } else {
                size_t done = 0;
                while (done < frame.data.size()) {
                    ssize_t wrote = write(out, frame.data.data() + done, frame.data.size() - done);
                    if (wrote <= 0) { over = true; break; }
                    done += wrote;
                }
                // A line "quit" on the input ends the stream, and all of "serve". An input that has ended says
                // nothing to a single stream: for a program that is started over SSH it has ended before the
                // first frame. The input of "serve" is the camera service's: when it ends, nobody is left to
                // ask for a camera or to hear of one.
                std::string line;
                int came = listening ? input.line(line, 0) : 0;
                if (came > 0 && !line.compare(0, 4, "quit")) leave = 1;
                else if (came < 0 && serving) leave = 1;
                else if (came < 0) listening = false;
            }
        }
        if (dated)
            say("camera: %d pictures, handed on %.0f ms after they were taken, the latest after %.0f ms", got,
                ages / dated, oldest);
        if (count > 0 && got > 1 && last > first)
            printf("frames: %d, %.1f a second, last brightness %.1f, spread %.1f\n", got,
                   (got - 1) * 1e9 / (last - first), sum, squares);
        if (count > 0 && got && file) {
            FILE *out = fopen(file, "wb");
            if (out) {
                fwrite(kept.data.data(), 1, kept.data.size(), out);
                fclose(out);
                printf("kept: %s, %dx%d NV12\n", file, kept.width, kept.height);
            }
        }
        if (count > 0 && got < count) result = 1;
    } while (false);
    {
        std::lock_guard<std::mutex> hold(ours->lock);
        ours->closing = true;
        ours->changed.notify_all();
    }
    if (asking.joinable()) asking.join();
    good(session->flush(), "flush");
    if (good(session->close(), "close")) say("camera: closed");
    for (auto &each : ours->buffers) AHardwareBuffer_release(each.second.memory);
    return result;
}

// Opens the pipe that a stream was asked for, for writing, once its reader is there: the one who asked opens it
// for reading and waits. -1, with the reason said, if this is no such pipe or nobody comes to read it.
static int pipe_for(const char *path)
{
    for (int tries = 0; !leave && tries < 500; tries++) {
        int pipe = open(path, O_WRONLY | O_NONBLOCK | O_CLOEXEC);
        if (pipe >= 0) {
            struct stat about;
            if (fstat(pipe, &about) || !S_ISFIFO(about.st_mode)) {
                say("camera: %s is not a pipe", path);
                close(pipe);
                return -1;
            }
            // Writing waits for the reader from here on, as into any pipe.
            fcntl(pipe, F_SETFL, fcntl(pipe, F_GETFL) & ~O_NONBLOCK);
            return pipe;
        }
        // Without a reader yet, the kernel says that there is no such device.
        if (errno != ENXIO) {
            say("camera: %s: %s", path, strerror(errno));
            return -1;
        }
        usleep(20000);
    }
    if (!leave) say("camera: nobody reads %s", path);
    return -1;
}

static int serve(void)
{
    std::shared_ptr<ICameraProvider> service = service_with_watcher();
    Input input;
    if (!service) return 1;
    printf("ready\n");
    auto looked = std::chrono::steady_clock::now();
    while (!leave) {
        std::string request;
        int came = input.line(request, 200);
        if (came < 0 || (came > 0 && !request.compare(0, 4, "quit"))) break;
        if (!came) {
            // Without Android's camera service there is nothing left to do here, and the corner ends with us.
            if (std::chrono::steady_clock::now() - looked < std::chrono::seconds(1)) continue;
            looked = std::chrono::steady_clock::now();
            if (AIBinder_ping(service->asBinder().get()) == STATUS_OK) continue;
            say("camera: Android's camera service has gone.");
            return 1;
        }
        char name[128], path[256];
        int width = 0, height = 0;
        if (sscanf(request.c_str(), "stream %127s %dx%d %255s", name, &width, &height, path) != 4) {
            say("camera: not understood: %.80s", request.c_str());
            continue;
        }
        int pipe = pipe_for(path);
        int result = pipe < 0 ? 1 : run(service, name, width, height, 0, nullptr, pipe, input, true);
        if (pipe >= 0) close(pipe);
        printf("off %d\n", result);
        looked = std::chrono::steady_clock::now();
    }
    return 0;
}

int main(int count, char **words)
{
    int width = 0, height = 0;
    Input input;
    setvbuf(stdout, nullptr, _IOLBF, 0);
    signal(SIGTERM, stop);
    signal(SIGINT, stop);
    signal(SIGHUP, stop);
    signal(SIGPIPE, SIG_IGN);
    if (count == 2 && !strcmp(words[1], "list")) return list();
    if (count == 2 && !strcmp(words[1], "serve")) return serve();
    if (count == 3 && !strcmp(words[1], "buffer") && sscanf(words[2], "%dx%d", &width, &height) == 2)
        return buffer(width, height);
    if (count >= 5 && !strcmp(words[1], "frames") && sscanf(words[3], "%dx%d", &width, &height) == 2
            && atoi(words[4]) > 0)
        return run(service_with_watcher(), words[2], width, height, atoi(words[4]), count > 5 ? words[5] : nullptr,
                   1, input, false);
    if (count == 4 && !strcmp(words[1], "stream") && sscanf(words[3], "%dx%d", &width, &height) == 2)
        return run(service_with_watcher(), words[2], width, height, 0, nullptr, 1, input, false);
    fprintf(stderr, "usage: tabula-camera list | buffer WIDTHxHEIGHT | frames NAME WIDTHxHEIGHT COUNT [FILE] | "
                    "stream NAME WIDTHxHEIGHT | serve\n");
    return 2;
}
