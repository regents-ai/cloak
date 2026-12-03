import Darwin
import Foundation

/// Keeps the directory selected for this operation open while its files are read.
final class ApprovedCollectionDirectory {
    struct Identity: Equatable, Sendable {
        let device: dev_t
        let inode: ino_t
        init(_ info: stat) { device = info.st_dev; inode = info.st_ino }
    }

    let url: URL
    let identity: Identity
    private let descriptor: FileHandle

    init(_ url: URL) throws {
        self.url = url.standardizedFileURL
        let expected = Self.physicalPath(self.url.path)
        let fd = open(expected, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else { throw CocoaError(.fileReadNoPermission) }
        descriptor = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        var info = stat()
        guard fstat(fd, &info) == 0, Self.path(of: fd) == expected else { throw CocoaError(.fileReadNoPermission) }
        identity = Identity(info)
    }

    // These two macOS system aliases are also accepted when they are the selected root.
    static func physicalPath(_ path: String) -> String {
        if path == "/tmp" || path == "/var" || path.hasPrefix("/tmp/") || path.hasPrefix("/var/") { return "/private" + path }
        return path
    }

    private static func path(of fd: Int32) -> String? {
        var buffer = [CChar](repeating: 0, count: Int(MAXPATHLEN))
        guard fcntl(fd, F_GETPATH, &buffer) == 0 else { return nil }
        return String(decoding: buffer.prefix(while: { $0 != 0 }).map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }

    func check() throws {
        let expected = Self.physicalPath(url.path)
        var info = stat()
        guard Self.path(of: descriptor.fileDescriptor) == expected, lstat(expected, &info) == 0,
              (info.st_mode & S_IFMT) == S_IFDIR, Identity(info) == identity else { throw CocoaError(.fileReadNoPermission) }
    }

    func relativePath(of source: URL) throws -> String {
        let path = source.standardizedFileURL.path
        let prefix = url.path == "/" ? "/" : url.path + "/"
        guard path.hasPrefix(prefix), path.count > prefix.count else { throw CocoaError(.fileReadNoPermission) }
        return String(path.dropFirst(prefix.count))
    }

    func read(_ source: URL, limit: Int) throws -> Data {
        try check()
        let parts = try relativePath(of: source).split(separator: "/")
        var fd = dup(descriptor.fileDescriptor)
        guard fd >= 0 else { throw CocoaError(.fileReadNoPermission) }
        for (i, part) in parts.enumerated() {
            let flags = O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC | (i + 1 < parts.count ? O_DIRECTORY : 0)
            let next = openat(fd, String(part), flags)
            close(fd)
            guard next >= 0 else { throw CocoaError(.fileReadNoPermission) }
            fd = next
        }
        let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? file.close() }
        let expected = Self.physicalPath(source.standardizedFileURL.path)
        var info = stat()
        guard fstat(fd, &info) == 0, (info.st_mode & S_IFMT) == S_IFREG,
              info.st_size >= 0, info.st_size <= limit, Self.path(of: fd) == expected else { throw CocoaError(.fileReadNoPermission) }
        let data = try file.read(upToCount: Int(info.st_size) + 1) ?? Data()
        guard data.count == info.st_size, Self.path(of: fd) == expected else { throw CocoaError(.fileReadCorruptFile) }
        try check()
        return data
    }
}
