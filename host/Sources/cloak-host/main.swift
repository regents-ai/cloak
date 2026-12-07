import CloakHost
import Foundation

let usage = "usage: cloak-host --kernel <Image> --initrd <initrd.gz> --cases <cases.jsonl> --worker <cloak-rewriter-llama> --name <model> --dir <model directory> --tor <tor> --tor-data <tor's folder> [--disk <image> --disk-key <key file> [--new-disk]] [--serve [--door <socket file>] [--runner <socket file>] [--pay <socket file>]]"
let flags = ["--kernel", "--initrd", "--cases", "--worker", "--name", "--dir", "--tor", "--tor-data"]
let diskFlags = ["--disk", "--disk-key"], servingFlags = ["--door", "--runner", "--pay"]

let (arguments, serving, newDisk) = {
    var parsed = [String: String](), serve = false, newDisk = false
    var rest = CommandLine.arguments.dropFirst()
    while let flag = rest.popFirst() {
        if flag == "--serve", !serve { serve = true; continue }
        if flag == "--new-disk", !newDisk { newDisk = true; continue }
        guard (flags + diskFlags + servingFlags).contains(flag), parsed[flag] == nil, let value = rest.popFirst() else { fail(usage) }
        parsed[flag] = value
    }
    let disk = diskFlags.allSatisfy { parsed[$0] != nil }
    guard flags.allSatisfy({ parsed[$0] != nil }), serve || servingFlags.allSatisfy({ parsed[$0] == nil }),
          disk || (diskFlags.allSatisfy({ parsed[$0] == nil }) && !newDisk && parsed["--pay"] == nil) else { fail(usage) }
    return (parsed, serve, newDisk)
}()

func path(_ flag: String) -> URL { URL(filePath: arguments[flag]!) }
func fail(_ message: String) -> Never { log(message); exit(2) }
signal(SIGPIPE, SIG_IGN)

let worker = path("--worker"), workerArguments = ["--name", arguments["--name"]!, "--dir", arguments["--dir"]!]
let channel: WorkerChannel
do { channel = try await WorkerChannel.start(executable: worker, arguments: workerArguments) }
catch { fail("cannot start the worker: \(error)") }

let relay = Relay(worker: channel) { [worker, workerArguments] in
    do { let next = try await WorkerChannel.start(executable: worker, arguments: workerArguments); log("started a new worker"); return next }
    catch { log("cannot start a new worker: \(error); every later rewrite fails"); return nil }
}

let guest: Guest
do {
    let disk = try arguments["--disk"].map { try Guest.PaymentDisk(image: URL(filePath: $0), key: try Data(contentsOf: path("--disk-key")), isNew: newDisk) }
    guest = try Guest(kernel: path("--kernel"), console: serving ? .standardError : .standardOutput, bootFolder: FileManager.default.temporaryDirectory, disk: disk)
} catch { fail("invalid guest: \(error)") }

let tor: Tor
do { tor = try await Tor.start(executable: path("--tor"), data: path("--tor-data")) }
catch { fail("cannot start Tor: \(error)") }

do {
    try await guest.prepare(base: path("--initrd"), cases: try Data(contentsOf: path("--cases")), model: arguments["--name"]!,
                            relay: relay, tor: tor, cover: true, serve: serving,
                            door: arguments["--door"].map { door in { carry($0, to: door) } })
    if let tasks = arguments["--runner"] { try serve(at: tasks, on: guest, with: runTask) }
    if let payments = arguments["--pay"] { try serve(at: payments, on: guest, with: exchange) }
} catch { await tor.stop(); fail("\(error)") }

let (ends, ended) = AsyncStream.makeStream(of: Guest.End.self)
var status: Int32 = 1
do {
    try await guest.start { ended.yield($0) }
    if serving {
        Task {
            do {
                for try await line in FileHandle.standardInput.bytes.lines {
                    let answer: Data
                    do {
                        let sock = try await guest.connect(to: Sender.port)
                        answer = try await Sender.exchange(sock, request: { Data(line.utf8) }) { dep in
                            FileHandle.standardOutput.write(Data(#"{"keep":"#.utf8) + dep + Data("}\n".utf8))
                        }
                    } catch { answer = (try? JSONEncoder().encode(["host": "\(error)"])) ?? Data() }
                    FileHandle.standardOutput.write(answer + Data("\n".utf8))
                }
            } catch { log("cannot read the requests: \(error)") }
            try? await guest.stop(); ended.yield(.poweredOff)
        }
    }
    for await end in ends {
        if case .failed(let error) = end { log("guest stopped: \(error)") } else { status = 0 }
        break
    }
} catch { log("cannot start the guest: \(error)") }
await relay.finish(); await tor.stop(); exit(status)

func withSocketAddress<T>(_ path: String, _ body: (UnsafePointer<sockaddr>, socklen_t) -> T) throws -> T {
    var addr = sockaddr_un(); addr.sun_family = sa_family_t(AF_UNIX)
    let bytes = Array(path.utf8)
    guard bytes.count < MemoryLayout.size(ofValue: addr.sun_path) else { throw POSIXError(.ENAMETOOLONG) }
    withUnsafeMutableBytes(of: &addr.sun_path) { $0.copyBytes(from: bytes) }
    return withUnsafePointer(to: &addr) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { body($0, socklen_t(MemoryLayout<sockaddr_un>.size)) } }
}

func carry(_ guest: Int32, to path: String) {
    Thread {
        defer { Darwin.close(guest) }
        let door = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard door >= 0 else { return }
        defer { Darwin.close(door) }
        guard (try? withSocketAddress(path, { Darwin.connect(door, $0, $1) })) == 0 else { log("cannot reach the door at \(path)"); return }
        let answered = DispatchSemaphore(value: 0)
        Thread { pump(from: door, to: guest); answered.signal() }.start()
        pump(from: guest, to: door); answered.wait()
    }.start()
}

func pump(from src: Int32, to dst: Int32) {
    var buf = [UInt8](repeating: 0, count: 1 << 16)
    while true {
        let n = buf.withUnsafeMutableBytes { Darwin.read(src, $0.baseAddress!, $0.count) }
        if n < 0, errno == EINTR { continue }
        guard n > 0, send(Data(buf.prefix(n)), to: dst) else { break }
    }
    Darwin.shutdown(src, SHUT_RDWR); Darwin.shutdown(dst, SHUT_RDWR)
}

func send(_ data: Data, to socket: Int32) -> Bool {
    var done = 0
    while done < data.count {
        let n = data.withUnsafeBytes { Darwin.write(socket, $0.baseAddress! + done, data.count - done) }
        if n < 0, errno == EINTR { continue }
        guard n > 0 else { return false }
        done += n
    }
    return true
}

func line(_ object: [String: Any]) -> Data { ((try? JSONSerialization.data(withJSONObject: object)) ?? Data()) + Data("\n".utf8) }

func serve(at path: String, on guest: Guest, with client: @escaping @Sendable (Int32, Guest) -> Void) throws {
    let server = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
    guard server >= 0, try withSocketAddress(path, { Darwin.bind(server, $0, $1) }) == 0, Darwin.listen(server, 16) == 0 else {
        throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
    }
    Thread {
        while true {
            let accepted = Darwin.accept(server, nil, nil)
            if accepted < 0 {
                if errno == EINTR { continue }
                log("cannot take a client at \(path): \(String(cString: strerror(errno)))"); return
            }
            Thread { client(accepted, guest) }.start()
        }
    }.start()
}

func runCancellableClient(_ client: Int32, work: @escaping @Sendable (Data) async throws -> Void) {
    var req = Data(), byte: UInt8 = 0
    while Darwin.read(client, &byte, 1) == 1, byte != UInt8(ascii: "\n") { req.append(byte) }
    let done = DispatchSemaphore(value: 0), watched = DispatchSemaphore(value: 0)
    let task = Task {
        defer { done.signal() }
        do { try await work(req) } catch { _ = send(line(["failed": "\(error)"]), to: client) }
    }
    Thread {
        var b: UInt8 = 0
        while Darwin.read(client, &b, 1) > 0 {}
        task.cancel(); watched.signal()
    }.start()
    done.wait(); Darwin.shutdown(client, SHUT_RDWR); watched.wait(); Darwin.close(client)
}

func runTask(_ client: Int32, on guest: Guest) {
    runCancellableClient(client) { raw in
        guard let req = try? JSONDecoder().decode(Runner.Request.self, from: raw) else {
            _ = send(line(["failed": "the request did not read"]), to: client); return
        }
        let sock = try await guest.connect(to: Runner.port)
        for try await event in Runner.run(sock, req) {
            let obj: [String: Any] = switch event {
            case .output(let d): ["output": String(decoding: d, as: UTF8.self)]
            case .error(let d): ["error": String(decoding: d, as: UTF8.self)]
            case .exited(let e): ["exited": ["status": e.status, "signalled": e.signalled]]
            }
            _ = send(line(obj), to: client)
        }
    }
}

func exchange(_ client: Int32, on guest: Guest) {
    runCancellableClient(client) { raw in
        guard let obj = (try? JSONSerialization.jsonObject(with: raw)) as? [String: Any],
              let letter = obj["frame"] as? String, letter.utf8.count == 1, let ask = Pay.Ask(rawValue: letter.utf8.first!),
              let fields = obj["payload"], JSONSerialization.isValidJSONObject(fields),
              let payload = try? JSONSerialization.data(withJSONObject: fields) else {
            _ = send(line(["failed": "the request did not read"]), to: client); return
        }
        let sock = try await guest.connect(to: Pay.port)
        for try await event in Pay.exchange(sock, ask, payload) {
            switch event {
            case .held(let d): _ = send(d + Data("\n".utf8), to: client)
            case .answer(let d): _ = send(Data(#"{"answer":"#.utf8) + d + Data("}\n".utf8), to: client)
            }
        }
    }
}
