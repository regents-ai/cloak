import Foundation
import os

/// Owner-only Application Support paths, atomic `0o600` writes, and `memset_s` zeroization.
public enum Places {
    public static func isDevBundleIdentifier(_ bundleIdentifier: String?) -> Bool {
        guard let id = bundleIdentifier else { return false }
        return id == "sh.regents.cloak.dev" || id.hasPrefix("sh.regents.cloak.dev.")
    }

    public static let walletPreviewSuffix: String? = {
        let preview = "sh.regents.cloak.dev.wallet-preview"
        guard let bundle = Bundle.main.bundleIdentifier else { return nil }
        if bundle == preview { return "" }
        return bundle.hasPrefix(preview + ".") ? String(bundle.dropFirst(preview.count)) : nil
    }()
    public static let isWalletPreview = walletPreviewSuffix != nil
    public static func devLabel(for bundleIdentifier: String?) -> String? {
        guard let id = bundleIdentifier, id.hasPrefix("sh.regents.cloak.dev.") else { return nil }
        let tail = id.dropFirst("sh.regents.cloak.dev.".count)
        guard tail.count == 1, let ch = tail.first, ch.isASCII, ch.isLetter else { return nil }
        return String(ch).uppercased()
    }
    public static let devLabel: String? = devLabel(for: Bundle.main.bundleIdentifier)
    public static var devDisplayName: String { devLabel.map { "Cloak Dev \($0)" } ?? "Cloak Dev" }
    public static let isDev: Bool = {
        isDevBundleIdentifier(Bundle.main.bundleIdentifier)
            || ProcessInfo.processInfo.environment["CLOAK_DEV"] == "1"
            || Bundle.main.bundleURL.lastPathComponent.hasPrefix("Cloak Dev")
    }()

    public static let support: URL = {
        if let suffix = walletPreviewSuffix {
            return URL.applicationSupportDirectory.appending(path: "Regents Cloak Wallet Preview" + (suffix.isEmpty ? "" : " " + suffix.dropFirst()))
        }
        return URL.applicationSupportDirectory.appending(path: isDev ? "Regents Cloak Dev" : "Regents Cloak")
    }()
    public static let control = support.appending(path: "control")
    public static let socket = control.appending(path: "cloak.sock")
    public static let lock = control.appending(path: "app.lock")

    public static func makeOwnerOnly(_ folder: URL) throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
    }

    public static func rejectSymlinkPath(_ url: URL) throws {
        let comps = url.pathComponents
        guard !comps.isEmpty else { throw POSIXError(.EINVAL) }
        var acc = ""
        for comp in comps {
            if comp == ".." { throw POSIXError(.EACCES) }
            if comp == "/" {
                acc = "/"
                continue
            }
            acc = acc == "/" ? "/\(comp)" : "\(acc)/\(comp)"
            var st = stat()
            if Darwin.lstat(acc, &st) == 0 {
                if (st.st_mode & S_IFMT) == S_IFLNK {
                    if (acc == "/var" || acc == "/tmp"),
                       let dst = try? FileManager.default.destinationOfSymbolicLink(atPath: acc),
                       dst == "private/var" || dst == "private/tmp" {
                        continue
                    }
                    throw POSIXError(.ELOOP)
                }
            } else if errno != ENOENT && errno != ENOTDIR {
                throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
            }
        }
    }

    public static func writeOwnerOnlyAtomically(_ data: Data, to url: URL, excludeFromBackup: Bool = false) throws {
        let dir = url.deletingLastPathComponent()
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let tempURL = dir.appending(path: ".\(url.lastPathComponent).tmp-\(UUID().uuidString)")
        let fd = Darwin.open(tempURL.path, O_WRONLY | O_CREAT | O_EXCL, S_IRUSR | S_IWUSR)
        guard fd >= 0 else { throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
        var closed = false
        defer { if !closed { _ = Darwin.close(fd) } }
        try data.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return }
            var written = 0
            while written < raw.count {
                let n = Darwin.write(fd, base.advanced(by: written), raw.count - written)
                if n < 0 {
                    let err = errno; _ = Darwin.close(fd); closed = true
                    try? FileManager.default.removeItem(at: tempURL)
                    throw POSIXError(POSIXErrorCode(rawValue: err) ?? .EIO)
                }
                written += n
            }
        }
        _ = Darwin.fsync(fd); _ = Darwin.close(fd); closed = true
        if Darwin.rename(tempURL.path, url.path) != 0 {
            let err = errno
            try? FileManager.default.removeItem(at: tempURL)
            throw POSIXError(POSIXErrorCode(rawValue: err) ?? .EIO)
        }
        if excludeFromBackup {
            var values = URLResourceValues(); values.isExcludedFromBackup = true
            var mutable = url; try? mutable.setResourceValues(values)
        }
    }

    public static func zeroize(_ bytes: inout [UInt8]) {
        guard !bytes.isEmpty else { return }
        bytes.withUnsafeMutableBytes(zeroizeRaw)
    }

    public static func zeroize(_ data: inout Data) {
        guard !data.isEmpty else { return }
        data.withUnsafeMutableBytes(zeroizeRaw)
    }

    private static func zeroizeRaw(_ buf: UnsafeMutableRawBufferPointer) {
        if let base = buf.baseAddress, buf.count > 0 { _ = Darwin.memset_s(base, buf.count, 0, buf.count) }
    }
}

public enum Instance {
    public static func claim() throws(ControlError) -> Bool {
        let file = open(Places.lock.path, O_CREAT | O_RDWR | O_CLOEXEC, 0o600)
        guard file >= 0 else { throw .failed("cannot open \(Places.lock.path): \(String(cString: strerror(errno)))") }
        if flock(file, LOCK_EX | LOCK_NB) == 0 { return true }
        close(file)
        return false
    }
}

/// Owner-only Unix domain control socket server (MAC05), published atomically via rename.
public final class ControlServer: Sendable {
    public typealias Handler = @Sendable (Request) async -> Response
    static let requestLimit = 64 << 10
    static let requestTimeout = timeval(tv_sec: 5, tv_usec: 0)
    private static let logger = Logger(subsystem: "sh.regents.cloak.app", category: "control")

    private let path: URL
    private let source: any DispatchSourceRead

    public init(path: URL, handler: @escaping Handler) throws(ControlError) {
        let listener = socket(AF_UNIX, SOCK_STREAM, 0)
        guard listener >= 0 else { throw .system("socket") }
        _ = fcntl(listener, F_SETFD, FD_CLOEXEC)
        // Match the ten bytes of cloak.sock so bind and connect have the same path limit.
        let staging = path.deletingLastPathComponent().appending(path: String(format: ".c%08x", getpid()))
        unlink(staging.path)
        let bound = withAddress(staging.path) { bind(listener, $0, $1) } == 0
        guard bound, chmod(staging.path, 0o600) == 0, listen(listener, 16) == 0,
              rename(staging.path, path.path) == 0, fcntl(listener, F_SETFL, O_NONBLOCK) == 0
        else {
            let error = ControlError.system("cannot publish \(path.path)")
            Darwin.close(listener); unlink(staging.path); throw error
        }
        let source = DispatchSource.makeReadSource(fileDescriptor: listener, queue: DispatchQueue(label: "sh.regents.cloak.control"))
        source.setEventHandler { Self.acceptWaiting(listener, handler: handler) }
        source.setCancelHandler { Darwin.close(listener) }
        source.resume()
        self.path = path; self.source = source
    }

    public func close() { source.cancel(); unlink(path.path) }

    private static func acceptWaiting(_ listener: Int32, handler: @escaping Handler) {
        while true {
            let conn = accept(listener, nil, nil)
            guard conn >= 0 else { return }
            var uid = uid_t(), gid = gid_t()
            guard getpeereid(conn, &uid, &gid) == 0, uid == getuid() else {
                logger.error("refused a control connection from user \(uid)"); Darwin.close(conn); continue
            }
            _ = fcntl(conn, F_SETFL, 0); _ = fcntl(conn, F_SETFD, FD_CLOEXEC)
            var timeout = requestTimeout, one: Int32 = 1
            setsockopt(conn, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
            setsockopt(conn, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
            DispatchQueue.global().async {
                guard let request = readRequest(conn) else {
                    logger.error("refused a control connection that sent no valid request"); Darwin.close(conn); return
                }
                Task {
                    let response = await handler(request)
                    var line = (try? ControlCoding.encoder().encode(response)) ?? Data()
                    line.append(0x0a)
                    writeAll(conn, line)
                    Darwin.close(conn)
                }
            }
        }
    }

    private static func readRequest(_ conn: Int32) -> Request? {
        var data = Data(), buffer = [UInt8](repeating: 0, count: 4096)
        while !data.contains(0x0a) {
            let n = read(conn, &buffer, buffer.count)
            if n < 0, errno == EINTR { continue }
            guard n > 0, data.count + n <= requestLimit else { return nil }
            data.append(contentsOf: buffer[..<n])
        }
        let line = data.prefix { $0 != 0x0a }
        guard data.count == line.count + 1,
              let req = try? ControlCoding.decoder().decode(Request.self, from: line),
              req.version == StatusDocument.currentVersion else { return nil }
        return req
    }
}

public enum ControlClient {
    static let responseLimit = 16 << 20
    static let ioTimeout = timeval(tv_sec: 60, tv_usec: 0)
    static let longOperationTimeout = timeval(tv_sec: 240, tv_usec: 0)

    static func receiveTimeout(for command: Command) -> timeval {
        switch command {
        case .start, .resume, .verify: longOperationTimeout
        case .status, .pause, .stop, .doctor: ioTimeout
        }
    }

    public static func send(_ request: Request) throws(ControlError) -> Response {
        let conn = socket(AF_UNIX, SOCK_STREAM, 0)
        guard conn >= 0 else { throw .system("socket") }
        defer { close(conn) }
        var one: Int32 = 1, sendTimeout = ioTimeout, recvTimeout = receiveTimeout(for: request.command)
        setsockopt(conn, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
        setsockopt(conn, SOL_SOCKET, SO_RCVTIMEO, &recvTimeout, socklen_t(MemoryLayout<timeval>.size))
        setsockopt(conn, SOL_SOCKET, SO_SNDTIMEO, &sendTimeout, socklen_t(MemoryLayout<timeval>.size))
        guard withAddress(Places.socket.path, { connect(conn, $0, $1) }) == 0 else {
            if errno == ENOENT || errno == ECONNREFUSED { throw .notRunning }
            throw .system("cannot reach \(Places.socket.path)")
        }
        var line = (try? ControlCoding.encoder().encode(request)) ?? Data()
        line.append(0x0a)
        guard writeAll(conn, line) else {
            if errno == EAGAIN || errno == EWOULDBLOCK { throw .failed("timed out waiting for Cloak") }
            throw .refused
        }
        var data = Data(), buffer = [UInt8](repeating: 0, count: 1 << 16)
        while true {
            let n = read(conn, &buffer, buffer.count)
            if n < 0 {
                if errno == EINTR { continue }
                if errno == EAGAIN || errno == EWOULDBLOCK { throw .failed("timed out waiting for Cloak") }
                throw .system("read")
            }
            if n == 0 { break }
            guard data.count + n <= responseLimit else { throw .failed("control response exceeded 16 MiB limit") }
            data.append(contentsOf: buffer[..<n])
        }
        guard !data.isEmpty else { throw .refused }
        do { return try ControlCoding.decoder().decode(Response.self, from: data) }
        catch { throw .failed("unreadable response: \(error)") }
    }
}

public enum ControlError: Error, Equatable, CustomStringConvertible {
    case notRunning, refused, failed(String)
    static func system(_ what: String) -> ControlError { .failed("\(what): \(String(cString: strerror(errno)))") }
    public var description: String {
        switch self {
        case .notRunning: "Cloak isn't open."
        case .refused: "Cloak refused the request."
        case .failed(let detail): detail
        }
    }
}

@discardableResult
private func writeAll(_ socket: Int32, _ data: Data) -> Bool {
    var done = 0
    while done < data.count {
        let n = data.withUnsafeBytes { write(socket, $0.baseAddress! + done, data.count - done) }
        if n < 0, errno == EINTR { continue }
        guard n > 0 else { return false }
        done += n
    }
    return true
}

private func withAddress(_ path: String, _ body: (UnsafePointer<sockaddr>, socklen_t) -> Int32) -> Int32 {
    var address = sockaddr_un()
    let bytes = Array(path.utf8)
    guard bytes.count < MemoryLayout.size(ofValue: address.sun_path) else { errno = ENAMETOOLONG; return -1 }
    address.sun_family = sa_family_t(AF_UNIX)
    address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
    withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: bytes) }
    return withUnsafePointer(to: &address) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { body($0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
    }
}
