import CloakControl
import CloakHost
import CryptoKit
import Foundation
import Security

enum PaymentDisk {
    static let size: off_t = 1 << 30
    static let header = 16 << 20

    @concurrent
    static func attach(_ image: URL) async throws(Failure) -> Guest.PaymentDisk {
        let blank: Bool
        do { try Places.makeOwnerOnly(image.deletingLastPathComponent()); blank = try made(image) }
        catch { throw Failure(.guestFailed, "cannot make the payment disk's image: \(error)") }
        do {
            let key: Data
            if let found = try await PaymentDiskKey.find() { key = found }
            else if blank { key = try await PaymentDiskKey.make() }
            else { throw Failure(.guestFailed, "the payment disk's key is not in the keychain, and its image holds a disk") }
            return try Guest.PaymentDisk(image: image, key: key, isNew: blank)
        } catch let failure as Failure { throw failure }
        catch { throw Failure(.guestFailed, "cannot read the payment disk's key: \(error)") }
    }

    private static func made(_ image: URL) throws -> Bool {
        let file = open(image.path, O_CREAT | O_RDWR | O_CLOEXEC, 0o600)
        guard file >= 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        defer { close(file) }
        var info = stat()
        guard fstat(file, &info) == 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        if info.st_size == 0 {
            guard ftruncate(file, size) == 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
            return true
        }
        var start = [UInt8](repeating: 0, count: header)
        let n = pread(file, &start, header, 0)
        guard n >= 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        return start[..<n].allSatisfy { $0 == 0 }
    }
}

enum PaymentDiskKey {
    static let service = KeychainStore.service("sh.regents.cloak.paydisk")
    struct Failure: Error, CustomStringConvertible { let status: OSStatus; var description: String { "keychain status \(status)" } }
    private static var item: [String: Any] { [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: "payment disk"] }

    @concurrent static func find() async throws(Failure) -> Data? {
        let r = KeychainStore.readData(matching: item, migrationLabel: "Regents Cloak payment disk")
        guard r.status != errSecItemNotFound else { return nil }
        guard r.status == errSecSuccess, let d = r.data, d.count == 32 else { throw Failure(status: r.status) }
        return d
    }

    @concurrent static func make() async throws(Failure) -> Data {
        let key = SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
        let st = KeychainStore.addUnique(base: item, label: "Regents Cloak payment disk", data: key)
        guard st == errSecSuccess else { throw Failure(status: st) }
        return key
    }
}
