import Foundation
import Virtualization

/// Isolated Linux guest VM (2 vCPU, 2048 MiB demand-paged boot RAM w/ 512 MiB idle virtio-balloon, no network device, vsock ports only).
@MainActor
public final class Guest: NSObject {
    public enum End: Sendable, Equatable { case poweredOff, failed(String) }
    public static let doorPort: UInt32 = 8742
    public static let defaultMemorySize: UInt64 = 2048 << 20
    public static let idleBalloonTargetBytes: UInt64 = 512 << 20
    private static let bootPrefix = "cloak-"

    public struct PaymentDisk: Sendable {
        public let image: URL; public let key: Data; public let isNew: Bool
        public init(image: URL, key: Data, isNew: Bool) throws {
            guard key.count == 32 else { throw GuestError(description: "the payment disk's key is not 32 bytes") }
            self.image = image; self.key = key; self.isNew = isNew
        }
    }

    private let configuration: VZVirtualMachineConfiguration
    private let bootDirectory: URL
    private let disk: PaymentDisk?
    private let listener = VZVirtioSocketListener()
    private var machine: VZVirtualMachine?
    private var relays: (rewrite: Relay, tor: TorRelay, door: ((Int32) -> Void)?)?
    private var ended: ((End) -> Void)?

    public init(kernel: URL, console: FileHandle, bootFolder: URL, disk: PaymentDisk? = nil, memorySize: UInt64 = Guest.defaultMemorySize) throws {
        bootDirectory = bootFolder.appending(path: Self.bootPrefix + UUID().uuidString)
        let boot = VZLinuxBootLoader(kernelURL: kernel)
        boot.initialRamdiskURL = bootDirectory.appending(path: "initrd"); boot.commandLine = "console=hvc0 quiet"
        let serial = VZVirtioConsoleDeviceSerialPortConfiguration()
        serial.attachment = VZFileHandleSerialPortAttachment(fileHandleForReading: nil, fileHandleForWriting: console)
        configuration = VZVirtualMachineConfiguration()
        configuration.cpuCount = 2; configuration.memorySize = memorySize; configuration.bootLoader = boot
        configuration.serialPorts = [serial]
        configuration.socketDevices = [VZVirtioSocketDeviceConfiguration()]
        configuration.entropyDevices = [VZVirtioEntropyDeviceConfiguration()]
        configuration.memoryBalloonDevices = [VZVirtioTraditionalMemoryBalloonDeviceConfiguration()]
        if let disk {
            let image = try VZDiskImageStorageDeviceAttachment(url: disk.image, readOnly: false, cachingMode: .automatic, synchronizationMode: .full)
            configuration.storageDevices = [VZVirtioBlockDeviceConfiguration(attachment: image)]
        }
        try configuration.validate()
        self.disk = disk
        super.init()
        listener.delegate = self
    }

    public func reclaimIdleMemory(targetBytes: UInt64 = Guest.idleBalloonTargetBytes) {
        guard let balloon = machine?.memoryBalloonDevices.first as? VZVirtioTraditionalMemoryBalloonDevice else { return }
        balloon.targetVirtualMachineMemorySize = min(max(targetBytes, 512 << 20), configuration.memorySize)
    }

    public func restoreFullMemory() {
        (machine?.memoryBalloonDevices.first as? VZVirtioTraditionalMemoryBalloonDevice)?.targetVirtualMachineMemorySize = configuration.memorySize
    }

    public func prepare(base: URL, cases: Data, model: String, relay: Relay, tor: Tor, cover: Bool, serve: Bool, door: ((Int32) -> Void)?) async throws {
        var entries: [BootFiles.Entry] = [
            .init(path: "run/cloak/adapter-token", mode: 0o400, uid: 1001, gid: 1001, data: hex(relay.token)),
            .init(path: "run/cloak/rewriter-key", mode: 0o440, uid: 0, gid: 1003, data: hex(randomBytes(32))),
            .init(path: "etc/cloak/cases.jsonl", mode: 0o444, uid: 0, gid: 0, data: cases),
            .init(path: "etc/cloak/model", mode: 0o444, uid: 0, gid: 0, data: Data(model.utf8)),
        ]
        if !cover { entries.append(.init(path: "etc/cloak/cover.json", mode: 0o444, uid: 0, gid: 0, data: Data(#"{"urls":[]}"#.utf8))) }
        if serve { entries.append(.init(path: "etc/cloak/serve", mode: 0o444, uid: 0, gid: 0, data: Data())) }
        if let disk {
            entries.append(.init(path: "run/cloak/pay-disk-key", mode: 0o400, uid: 0, gid: 0, data: disk.key))
            if disk.isNew { entries.append(.init(path: "etc/cloak/pay-disk-new", mode: 0o444, uid: 0, gid: 0, data: Data())) }
        }
        do { try await Self.writeBootFiles(base: base, entries: entries, to: bootDirectory) }
        catch { removeBootFiles(); throw error }
        relays = (relay, TorRelay(tor: tor), door)
    }

    @concurrent
    private static func writeBootFiles(base: URL, entries: [BootFiles.Entry], to bootDirectory: URL) async throws {
        let initrd = BootFiles.initrd(base: try Data(contentsOf: base), entries: entries)
        try FileManager.default.createDirectory(at: bootDirectory, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        guard FileManager.default.createFile(atPath: bootDirectory.appending(path: "initrd").path, contents: initrd, attributes: [.posixPermissions: 0o600]) else {
            throw GuestError(description: "cannot write the boot files")
        }
    }

    public func start(ended: @escaping (End) -> Void) async throws {
        defer { removeBootFiles() }
        let machine = VZVirtualMachine(configuration: configuration)
        machine.delegate = self; self.machine = machine; self.ended = ended
        try await machine.start()
        let sock = machine.socketDevices[0] as! VZVirtioSocketDevice
        sock.setSocketListener(listener, forPort: Relay.port)
        sock.setSocketListener(listener, forPort: TorRelay.port)
        if relays?.door != nil { sock.setSocketListener(listener, forPort: Self.doorPort) }
    }

    public func connect(to port: UInt32) async throws -> Int32 {
        guard let device = machine?.socketDevices.first as? VZVirtioSocketDevice else { throw GuestError(description: "the guest is not running") }
        return try await withCheckedThrowingContinuation { cont in
            device.connect(toPort: port) { result in
                cont.resume(with: result.flatMap { conn in
                    let fd = dup(conn.fileDescriptor); conn.close()
                    return fd >= 0 ? .success(fd) : .failure(GuestError(description: "cannot take the connection"))
                })
            }
        }
    }

    public func stop() async throws {
        ended = nil
        guard let machine, machine.canStop else { return }
        try await machine.stop()
    }

    private func removeBootFiles() { try? FileManager.default.removeItem(at: bootDirectory) }

    public static func removeBootFiles(in bootFolder: URL) throws {
        for name in try FileManager.default.contentsOfDirectory(atPath: bootFolder.path)
        where name.hasPrefix(bootPrefix) && UUID(uuidString: String(name.dropFirst(bootPrefix.count))) != nil {
            try FileManager.default.removeItem(at: bootFolder.appending(path: name))
        }
    }

    private func end(_ end: End) { let cb = ended; ended = nil; cb?(end) }
}

extension Guest: @preconcurrency VZVirtualMachineDelegate {
    public func guestDidStop(_ virtualMachine: VZVirtualMachine) { end(.poweredOff) }
    public func virtualMachine(_ virtualMachine: VZVirtualMachine, didStopWithError error: any Error) { end(.failed("\(error)")) }
}

extension Guest: @preconcurrency VZVirtioSocketListenerDelegate {
    public func listener(_ listener: VZVirtioSocketListener, shouldAcceptNewConnection connection: VZVirtioSocketConnection, from socketDevice: VZVirtioSocketDevice) -> Bool {
        let (rewrite, tor, door) = relays!
        let fd = dup(connection.fileDescriptor), port = connection.destinationPort
        connection.close()
        guard fd >= 0 else { return false }
        switch port { case TorRelay.port: tor.accept(fd); case Self.doorPort: door!(fd); default: rewrite.accept(fd) }
        return true
    }
}

struct GuestError: Error, CustomStringConvertible { let description: String }
func hex(_ data: Data) -> Data { Data(data.map { String(format: "%02x", $0) }.joined().utf8) }
