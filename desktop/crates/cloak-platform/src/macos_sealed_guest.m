// Narrow Virtualization.framework adapter. The Rust owner supplies the verified boot
// files and handles the one guest-initiated port. This VM has no NIC or host shares.
#import <Virtualization/Virtualization.h>
#import <Security/Security.h>
#import <fcntl.h>
#import <unistd.h>
#import <sys/socket.h>

// Match 0.11.12's PaymentDiskKey exactly. Only an explicit Start can request this,
// never a status read. A nonempty disk with a missing key must remain untouched.
static OSStatus readDiskKey(NSDictionary *attrs, uint8_t *output) {
    NSMutableDictionary *q = [attrs mutableCopy];
    q[(__bridge id)kSecReturnData] = @YES;
    CFTypeRef result = NULL;
    OSStatus status = SecItemCopyMatching((__bridge CFDictionaryRef)q, &result);
    NSData *bytes = CFBridgingRelease(result);
    if (status) return status;
    if (bytes.length != 32) return errSecDecode;
    [bytes getBytes:output length:32];
    return errSecSuccess;
}

OSStatus cloak_guest_disk_key(bool blank, bool ownerProfile, uint8_t *output) {
    @autoreleasepool {
        NSBundle *app = NSBundle.mainBundle;
        NSString *identifier = app.bundleIdentifier;
        BOOL production = [identifier isEqualToString:@"sh.regents.cloak"];
        if (production) {
            if (!ownerProfile) return errSecMissingEntitlement;
        } else if (![identifier hasPrefix:@"sh.regents.cloak.dev."] ||
                   [NSProcessInfo.processInfo.environment[@"CLOAK_DEV_NO_KEYCHAIN"] boolValue]) {
            return errSecNotAvailable;
        }
        NSString *service = production ? @"sh.regents.cloak.paydisk" :
            [identifier stringByAppendingString:@".paydisk"];
        NSDictionary *original = @{
            (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
            (__bridge id)kSecAttrService: service,
            (__bridge id)kSecAttrAccount: @"payment disk"
        };
        NSMutableDictionary *item = [original mutableCopy];
        NSURL *profile = [app.bundleURL URLByAppendingPathComponent:@"Contents/embedded.provisionprofile"];
        BOOL protected = production && [profile checkResourceIsReachableAndReturnError:nil];
        if (protected) {
            item[(__bridge id)kSecUseDataProtectionKeychain] = @YES;
            item[(__bridge id)kSecAttrAccessGroup] = @"367G3Z7G3J.sh.regents.cloak";
            OSStatus status = readDiskKey(item, output);
            if (status != errSecItemNotFound && status != errSecMissingEntitlement) return status;
        }
        OSStatus status = readDiskKey(original, output);
        if (status != errSecItemNotFound || !blank) return status;

        status = SecRandomCopyBytes(kSecRandomDefault, 32, output);
        if (status) return status;
        item[(__bridge id)kSecAttrLabel] = @"Regents Cloak payment disk";
        if (protected) item[(__bridge id)kSecAttrAccessible] = (__bridge id)kSecAttrAccessibleWhenUnlockedThisDeviceOnly;
        item[(__bridge id)kSecValueData] = [NSData dataWithBytes:output length:32];
        return SecItemAdd((__bridge CFDictionaryRef)item, NULL);
    }
}

typedef void (*AcceptRelay)(void *, int);
static const uint32_t kTorPort = 9050;

@interface CloakSealedGuest : NSObject <VZVirtioSocketListenerDelegate>
@property(strong) VZVirtualMachine *machine;
@property(strong) NSFileHandle *diskLock;
@property(strong) dispatch_queue_t queue;
@property void *context;
@property AcceptRelay acceptRelay;
@end

// Transfer ownership of the descriptor, never a borrowed VZ socket, across queues.
static int takeSocket(VZVirtioSocketConnection *conn) {
    if (!conn) return -1;
    int fd = fcntl(conn.fileDescriptor, F_DUPFD_CLOEXEC, 0);
    [conn close];
    int on = 1;
    if (fd >= 0 && setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof(on))) {
        close(fd);
        return -1;
    }
    return fd;
}

@implementation CloakSealedGuest
- (BOOL)listener:(VZVirtioSocketListener *)listener
    shouldAcceptNewConnection:(VZVirtioSocketConnection *)connection
    fromSocketDevice:(VZVirtioSocketDevice *)device {
    if (!self.context || connection.destinationPort != kTorPort) return NO;
    int fd = takeSocket(connection);
    if (fd < 0) return NO;
    self.acceptRelay(self.context, fd);
    return YES;
}

- (VZVirtioSocketDevice *)socket {
    VZSocketDevice *device = self.machine.socketDevices.firstObject;
    return [device isKindOfClass:VZVirtioSocketDevice.class] ? (VZVirtioSocketDevice *)device : nil;
}

- (void)shutdown {
    dispatch_sync(self.queue, ^{
        self.context = NULL;
        [self.socket removeSocketListenerForPort:kTorPort];
        // Keep the disk lock through the asynchronous stop. Never wait on the UI queue.
        if (self.machine.canStop) {
            [self.machine stopWithCompletionHandler:^(NSError *error) {
                (void)error;
                self.machine = nil;
                self.diskLock = nil;
            }];
        }
    });
}
@end

static NSURL *url(const char *path) {
    return [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
}

// Called off the UI thread. Running the VM on its own queue also avoids depending
// on the main run loop while Cloak is closing, asleep, or awaiting a system prompt.
void *cloak_guest_boot(const char *kernel, const char *ramdisk, const char *disk,
                       int diskFD, int console, void *context, AcceptRelay acceptRelay) {
    @autoreleasepool {
        NSFileHandle *log = [[NSFileHandle alloc] initWithFileDescriptor:console closeOnDealloc:YES];
        NSFileHandle *diskLock = diskFD < 0 ? nil : [[NSFileHandle alloc] initWithFileDescriptor:diskFD closeOnDealloc:YES];
        if (!VZVirtualMachine.supported) return NULL;
        VZLinuxBootLoader *boot = [[VZLinuxBootLoader alloc] initWithKernelURL:url(kernel)];
        boot.initialRamdiskURL = url(ramdisk);
        boot.commandLine = @"console=hvc0 quiet";
        VZVirtioConsoleDeviceSerialPortConfiguration *serial = [[VZVirtioConsoleDeviceSerialPortConfiguration alloc] init];
        serial.attachment = [[VZFileHandleSerialPortAttachment alloc] initWithFileHandleForReading:nil
                                                                      fileHandleForWriting:log];
        VZVirtualMachineConfiguration *cfg = [[VZVirtualMachineConfiguration alloc] init];
        cfg.CPUCount = 2;
        cfg.memorySize = 2ULL << 30;
        cfg.bootLoader = boot;
        cfg.serialPorts = @[serial];
        cfg.socketDevices = @[[[VZVirtioSocketDeviceConfiguration alloc] init]];
        cfg.entropyDevices = @[[[VZVirtioEntropyDeviceConfiguration alloc] init]];
        cfg.memoryBalloonDevices = @[[[VZVirtioTraditionalMemoryBalloonDeviceConfiguration alloc] init]];
        if (disk) {
            VZDiskImageStorageDeviceAttachment *image = [[VZDiskImageStorageDeviceAttachment alloc]
                initWithURL:url(disk) readOnly:NO cachingMode:VZDiskImageCachingModeAutomatic
                synchronizationMode:VZDiskImageSynchronizationModeFull error:nil];
            if (!image) return NULL;
            cfg.storageDevices = @[[[VZVirtioBlockDeviceConfiguration alloc] initWithAttachment:image]];
        }
        if (![cfg validateWithError:nil]) return NULL;
        CloakSealedGuest *g = [CloakSealedGuest new];
        g.diskLock = diskLock;
        g.queue = dispatch_queue_create("sh.regents.cloak.sealed-guest", DISPATCH_QUEUE_SERIAL);
        g.machine = [[VZVirtualMachine alloc] initWithConfiguration:cfg queue:g.queue];
        dispatch_semaphore_t started = dispatch_semaphore_create(0);
        __block BOOL ok = NO;
        dispatch_async(g.queue, ^{
            g.context = context;
            g.acceptRelay = acceptRelay;
            [g.machine startWithCompletionHandler:^(NSError *error) {
                if (!error && g.context && g.socket) {
                    VZVirtioSocketListener *listener = [[VZVirtioSocketListener alloc] init];
                    listener.delegate = g;
                    [g.socket setSocketListener:listener forPort:kTorPort];
                    ok = YES;
                }
                dispatch_semaphore_signal(started);
            }];
        });
        if (dispatch_semaphore_wait(started, dispatch_time(DISPATCH_TIME_NOW, 30 * NSEC_PER_SEC)) || !ok) {
            [g shutdown];
            return NULL;
        }
        return (__bridge_retained void *)g;
    }
}

int cloak_guest_connect(void *handle, uint32_t port) {
    @autoreleasepool {
        CloakSealedGuest *g = (__bridge CloakSealedGuest *)handle;
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        __block VZVirtioSocketConnection *connection;
        dispatch_async(g.queue, ^{
            if (g.machine.state != VZVirtualMachineStateRunning || !g.socket) {
                dispatch_semaphore_signal(done);
                return;
            }
            [g.socket connectToPort:port completionHandler:^(VZVirtioSocketConnection *conn, NSError *error) {
                connection = error ? nil : conn;
                dispatch_semaphore_signal(done);
            }];
        });
        if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC))) return -1;
        return takeSocket(connection);
    }
}

bool cloak_guest_running(void *handle) {
    CloakSealedGuest *g = (__bridge CloakSealedGuest *)handle;
    __block BOOL running;
    dispatch_sync(g.queue, ^{ running = g.machine.state == VZVirtualMachineStateRunning; });
    return running;
}

void cloak_guest_reclaim(void *handle) {
    CloakSealedGuest *g = (__bridge CloakSealedGuest *)handle;
    dispatch_async(g.queue, ^{
        id device = g.machine.memoryBalloonDevices.firstObject;
        if ([device isKindOfClass:VZVirtioTraditionalMemoryBalloonDevice.class]) {
            [device setTargetVirtualMachineMemorySize:512ULL << 20];
        }
    });
}

void cloak_guest_close(void *handle) {
    @autoreleasepool {
        CloakSealedGuest *g = (__bridge_transfer CloakSealedGuest *)handle;
        [g shutdown];
    }
}
