import AVFoundation
import CoreAudio
import Darwin
import Foundation
import Speech

private func writeStdout(_ line: String) {
    if let data = line.data(using: .utf8) {
        FileHandle.standardOutput.write(data)
    }
    fflush(stdout)
}

private func writeStderr(_ message: String) {
    let text = message.hasSuffix("\n") ? message : "\(message)\n"
    if let data = text.data(using: .utf8) {
        FileHandle.standardError.write(data)
    }
    fflush(stderr)
}

private func failAndExit(_ message: String, code: Int32 = 1) -> Never {
    writeStderr(message)
    exit(code)
}

private func sanitizeSingleLine(_ text: String) -> String {
    text
        .replacingOccurrences(of: "\r\n", with: " ")
        .replacingOccurrences(of: "\n", with: " ")
        .replacingOccurrences(of: "\r", with: " ")
        .trimmingCharacters(in: .whitespacesAndNewlines)
}

private func inputOpen() -> Bool {
    var descriptor = pollfd(fd: STDIN_FILENO, events: Int16(POLLIN), revents: 0)
    return poll(&descriptor, 1, 0) == 0
}

private func isPipeOrSocket(_ fd: Int32) -> Bool {
    var st = stat()
    guard fstat(fd, &st) == 0 else {
        return false
    }
    let kind = st.st_mode & S_IFMT
    return kind == S_IFIFO || kind == S_IFSOCK
}

private final class AtomicWaitBox<T>: @unchecked Sendable {
    private let lock = NSLock()
    private var done = false
    private var value: T

    init(_ initial: T) {
        self.value = initial
    }

    func complete(with newValue: T) {
        lock.lock()
        value = newValue
        done = true
        lock.unlock()
    }

    func isDone() -> Bool {
        lock.lock()
        let state = done
        lock.unlock()
        return state
    }

    func current() -> T {
        lock.lock()
        let v = value
        lock.unlock()
        return v
    }
}

private func pumpMainRunLoopUntil(_ box: AtomicWaitBox<some Any>, timeoutSeconds: TimeInterval) {
    let deadline = Date().addingTimeInterval(timeoutSeconds)
    while !box.isDone() && Date() < deadline {
        RunLoop.main.run(mode: .default, before: Date(timeIntervalSinceNow: 0.05))
    }
}

private func requestSpeechAuthorization() -> SFSpeechRecognizerAuthorizationStatus {
    let current = SFSpeechRecognizer.authorizationStatus()
    if current != .notDetermined {
        return current
    }
    let box = AtomicWaitBox<SFSpeechRecognizerAuthorizationStatus>(.notDetermined)
    SFSpeechRecognizer.requestAuthorization { status in
        box.complete(with: status)
    }
    pumpMainRunLoopUntil(box, timeoutSeconds: 30)
    return box.current()
}

private func requestMicrophoneAuthorization() -> AVAuthorizationStatus {
    let current = AVCaptureDevice.authorizationStatus(for: .audio)
    if current != .notDetermined {
        return current
    }
    let box = AtomicWaitBox<AVAuthorizationStatus>(.notDetermined)
    AVCaptureDevice.requestAccess(for: .audio) { granted in
        box.complete(with: granted ? .authorized : .denied)
    }
    pumpMainRunLoopUntil(box, timeoutSeconds: 30)
    return box.current()
}

private func makeOnDeviceRecognizer(_ locale: Locale) -> SFSpeechRecognizer {
    guard let recognizer = SFSpeechRecognizer(locale: locale),
          recognizer.locale.language.languageCode == locale.language.languageCode,
          recognizer.supportsOnDeviceRecognition else {
        failAndExit("On-device dictation isn’t installed for this language.", code: 4)
    }
    guard recognizer.isAvailable else {
        failAndExit("Enable Dictation in System Settings → Keyboard, or type instead.", code: 4)
    }
    return recognizer
}

private func ensureSpeechAuthorized() {
    switch requestSpeechAuthorization() {
    case .authorized:
        return
    case .restricted:
        failAndExit(
            "Speech Recognition is restricted by macOS policy on this Mac.",
            code: 2
        )
    case .denied:
        failAndExit(
            "Speech Recognition permission was denied. Enable Speech Recognition for Cloak "
                + "in System Settings > Privacy & Security > Speech Recognition.",
            code: 2
        )
    case .notDetermined:
        failAndExit(
            "Speech Recognition permission request timed out or was not granted.",
            code: 2
        )
    @unknown default:
        failAndExit("Speech Recognition permission is unavailable on this Mac.", code: 2)
    }
}

private func ensureMicrophoneAuthorized() {
    switch requestMicrophoneAuthorization() {
    case .authorized:
        return
    case .restricted:
        failAndExit(
            "Microphone access is restricted by macOS policy on this Mac.",
            code: 3
        )
    case .denied:
        failAndExit(
            "Microphone permission was denied. Enable Microphone access for Cloak "
                + "in System Settings > Privacy & Security > Microphone.",
            code: 3
        )
    case .notDetermined:
        failAndExit(
            "Microphone permission request timed out or was not granted.",
            code: 3
        )
    @unknown default:
        failAndExit("Microphone access is unavailable on this Mac.", code: 3)
    }
}

private final class LiveStreamSession: @unchecked Sendable {
    private let stateQueue = DispatchQueue(label: "sh.regents.cloak.dictate.state")
    private let engine = AVAudioEngine()
    private let request = SFSpeechAudioBufferRecognitionRequest()
    private let recognizer: SFSpeechRecognizer
    private var task: SFSpeechRecognitionTask?
    private var configObserver: NSObjectProtocol?
    private var termSource: DispatchSourceSignal?
    private var intSource: DispatchSourceSignal?
    private var stopRequested = false
    private var finished = false
    private var lastTranscript = ""

    init(recognizer: SFSpeechRecognizer) {
        self.recognizer = recognizer
    }

    func start() {
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = true
        if #available(macOS 13.0, *) {
            request.addsPunctuation = true
        }

        let inputNode = engine.inputNode
        let inputFormat = inputNode.outputFormat(forBus: 0)
        guard inputFormat.sampleRate > 0, inputFormat.channelCount > 0 else {
            failAndExit(
                "No active microphone input was found on this Mac. Check System Settings > Sound.",
                code: 4
            )
        }

        inputNode.removeTap(onBus: 0)
        let req = request
        inputNode.installTap(onBus: 0, bufferSize: 2048, format: inputFormat) { buffer, _ in
            req.append(buffer)
        }

        engine.prepare()
        guard inputOpen() else { exit(0) }
        do {
            try engine.start()
            writeStdout("READY\n")
        } catch {
            inputNode.removeTap(onBus: 0)
            failAndExit(
                "Could not start the microphone on this Mac: \(error.localizedDescription)",
                code: 4
            )
        }

        stateQueue.sync {
            configObserver = NotificationCenter.default.addObserver(
                forName: .AVAudioEngineConfigurationChange,
                object: engine,
                queue: nil
            ) { [weak self] _ in
                self?.abortWithError(
                    "Audio input device changed while dictating. Restart dictation to continue."
                )
            }
            installSignalAndEofHandlersLocked()
            task = recognizer.recognitionTask(with: request) { [weak self] result, error in
                self?.handleRecognitionEvent(result: result, error: error)
            }
        }
    }

    private func installSignalAndEofHandlersLocked() {
        signal(SIGTERM, SIG_IGN)
        signal(SIGINT, SIG_IGN)

        let term = DispatchSource.makeSignalSource(signal: SIGTERM, queue: stateQueue)
        term.setEventHandler { [weak self] in
            self?.requestCleanStopLocked()
        }
        term.resume()
        termSource = term

        let intr = DispatchSource.makeSignalSource(signal: SIGINT, queue: stateQueue)
        intr.setEventHandler { [weak self] in
            self?.requestCleanStopLocked()
        }
        intr.resume()
        intSource = intr

        if isPipeOrSocket(STDIN_FILENO) {
            DispatchQueue.global(qos: .utility).async { [weak self] in
                var buf = [UInt8](repeating: 0, count: 64)
                while true {
                    let n = Darwin.read(STDIN_FILENO, &buf, buf.count)
                    if n <= 0 {
                        if n < 0 && errno == EINTR {
                            continue
                        }
                        break
                    }
                }
                self?.stateQueue.async { [weak self] in
                    self?.requestCleanStopLocked()
                }
            }
        }
    }

    private func handleRecognitionEvent(result: SFSpeechRecognitionResult?, error: Error?) {
        let text = result.map { sanitizeSingleLine($0.bestTranscription.formattedString) }
        let final = result?.isFinal ?? false
        stateQueue.async { [weak self] in
            guard let self, !self.finished else {
                return
            }
            if let text {
                if final {
                    if text.isEmpty {
                        writeStderr("No speech detected. Try again.")
                        self.finishAndExitLocked(code: 5)
                    }
                    writeStdout("FINAL: \(text)\n")
                    self.finishAndExitLocked(code: 0)
                }
                if !text.isEmpty && text != self.lastTranscript {
                    writeStdout("PARTIAL: \(text)\n")
                    self.lastTranscript = text
                }
            }
            if let error {
                writeStderr(self.stopRequested ? "Check your draft or try again." : error.localizedDescription)
                self.finishAndExitLocked(code: 1)
            }
        }
    }

    private func requestCleanStopLocked() {
        guard !stopRequested, !finished else {
            return
        }
        stopRequested = true
        cleanupAudioLocked()
        request.endAudio()
        stateQueue.asyncAfter(deadline: .now() + .milliseconds(1500)) { [weak self] in
            guard let self, !self.finished else {
                return
            }
            writeStderr(self.lastTranscript.isEmpty ? "No speech detected. Try again." : "Check your draft before saving.")
            self.finishAndExitLocked(code: 1)
        }
    }

    private func abortWithError(_ message: String) {
        stateQueue.async { [weak self] in
            guard let self, !self.finished else {
                return
            }
            writeStderr(message)
            self.finishAndExitLocked(code: 1)
        }
    }

    private func cleanupAudioLocked() {
        if let obs = configObserver {
            NotificationCenter.default.removeObserver(obs)
            configObserver = nil
        }
        engine.inputNode.removeTap(onBus: 0)
        if engine.isRunning {
            engine.stop()
        }
    }

    private func finishAndExitLocked(code: Int32) -> Never {
        finished = true
        cleanupAudioLocked()
        task?.cancel()
        task = nil
        termSource?.cancel()
        intSource?.cancel()
        exit(code)
    }
}

private func transcribeWavFile(path: String, locale: Locale) -> Never {
    let url = URL(fileURLWithPath: path)
    var isDir: ObjCBool = false
    guard FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir),
        !isDir.boolValue
    else {
        failAndExit("WAV file was not found: \(path)", code: 5)
    }
    ensureSpeechAuthorized()
    let recognizer = makeOnDeviceRecognizer(locale)
    let request = SFSpeechURLRecognitionRequest(url: url)
    request.requiresOnDeviceRecognition = true
    request.shouldReportPartialResults = false
    if #available(macOS 13.0, *) {
        request.addsPunctuation = true
    }

    let stateQueue = DispatchQueue(label: "sh.regents.cloak.dictate.wav")
    final class WavState: @unchecked Sendable {
        var done = false
        var task: SFSpeechRecognitionTask?
    }
    let state = WavState()

    signal(SIGTERM, SIG_IGN)
    signal(SIGINT, SIG_IGN)
    let term = DispatchSource.makeSignalSource(signal: SIGTERM, queue: stateQueue)
    let intr = DispatchSource.makeSignalSource(signal: SIGINT, queue: stateQueue)
    let cancelOnSignal: () -> Void = {
        guard !state.done else {
            return
        }
        state.done = true
        state.task?.cancel()
        exit(130)
    }
    term.setEventHandler(handler: cancelOnSignal)
    intr.setEventHandler(handler: cancelOnSignal)
    term.resume()
    intr.resume()

    let task = recognizer.recognitionTask(with: request) { result, error in
        let final = result?.isFinal == true ? result?.bestTranscription.formattedString : nil
        stateQueue.async {
            guard !state.done else {
                return
            }
            if let final {
                state.done = true
                let text = final.trimmingCharacters(in: .whitespacesAndNewlines)
                if text.isEmpty { failAndExit("No speech detected in this file.", code: 5) }
                writeStdout("\(text)\n")
                exit(0)
            }
            if let error {
                state.done = true
                failAndExit(
                    "On-device WAV transcription failed: \(error.localizedDescription)",
                    code: 1
                )
            }
        }
    }
    stateQueue.sync {
        state.task = task
    }
    withExtendedLifetime((task, term, intr, state)) {
        RunLoop.main.run()
    }
    exit(0)
}

#if compiler(>=6.2)
// SpeechAnalyzer runs on device without the Siri or Keyboard Dictation service.
private enum InputFailure: Error {
    case noDevice, conversion, interrupted, overflow
}

private func micLevel(_ buffer: AVAudioPCMBuffer) -> Int {
    guard let samples = buffer.floatChannelData?[0] else { return 0 }
    var peak: Float = 0
    for frame in 0..<Int(buffer.frameLength) {
        peak = max(peak, abs(samples[frame * buffer.stride]))
    }
    // Five steps, from a quiet room to speech close to the mic.
    return min(5, Int(log10(1 + min(peak, 1) * 20_000) * 1.35))
}

// A coarse pitch for the live crown, in Hz. Compare short delayed copies of
// the same channel at about 4 kHz. No allocation or audio leaves this callback.
private func micPitch(_ buffer: AVAudioPCMBuffer) -> Int {
    guard let samples = buffer.floatChannelData?[0] else { return 0 }
    let step = max(1, Int(buffer.format.sampleRate / 4000))
    let rate = buffer.format.sampleRate / Double(step)
    let count = min(192, Int(buffer.frameLength) / step)
    let stride = step * buffer.stride
    let shortest = max(2, Int(rate / 420))
    let longest = min(count / 2, Int(rate / 75))
    guard longest > shortest else { return 0 }
    var best: Float = 0.62
    var period = 0
    for lag in shortest...longest {
        var product: Float = 0
        var power: Float = 0
        for i in 0..<(count - longest) {
            let a = samples[i * stride]
            let b = samples[(i + lag) * stride]
            product += a * b
            power += a * a + b * b
        }
        let score = 2 * product / max(power, 0.000001) - 0.001 * Float(lag)
        if score > best {
            best = score
            period = lag
        }
    }
    return period == 0 ? 0 : Int((rate / Double(period)).rounded())
}

@available(macOS 26, *)
private func transcriber(for requested: Locale) async -> SpeechTranscriber {
    guard SpeechTranscriber.isAvailable,
          let locale = await SpeechTranscriber.supportedLocale(equivalentTo: requested),
          await SpeechTranscriber.installedLocales.contains(where: { $0.identifier == locale.identifier })
    else {
        if requested.language.languageCode?.identifier == "es" {
            failAndExit("El dictado en español no está disponible. Puedes escribir la pregunta.")
        }
        let name = Locale.current.localizedString(forIdentifier: requested.identifier) ?? requested.identifier
        failAndExit("On-device speech for \(name) isn’t installed. Choose another language or type.", code: 4)
    }
    return SpeechTranscriber(locale: locale, preset: .progressiveTranscription)
}

// The tap's input is reusable. Copy and resample each block before handing it off.
@available(macOS 26, *)
private func convertedInput(_ buffer: AVAudioPCMBuffer, using converter: AVAudioConverter) throws -> AVAudioPCMBuffer? {
    let format = converter.outputFormat
    let frames = ceil(Double(buffer.frameLength) * format.sampleRate / buffer.format.sampleRate) + 32
    guard let out = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames)) else {
        throw InputFailure.conversion
    }
    var pending: AVAudioPCMBuffer? = buffer
    var error: NSError?
    let status = converter.convert(to: out, error: &error) { _, flag in
        flag.pointee = pending == nil ? .noDataNow : .haveData
        defer { pending = nil }
        return pending
    }
    guard error == nil, status != .error else { throw InputFailure.conversion }
    return out.frameLength == 0 ? nil : out
}

@available(macOS 26, *)
private func macMicrophone() -> AudioDeviceID? {
    guard let devices = try? AudioHardwareSystem.shared.devices else { return nil }
    return devices.first { device in
        (try? device.transportType) == kAudioDeviceTransportTypeBuiltIn &&
        (try? device.isAlive) == true &&
        (try? device.inputStreamConfiguration)?.contains { $0.mNumberChannels > 0 } == true
    }?.id
}

@available(macOS 26, *)
private func microphone(
    _ speech: (SpeechAnalyzer, SpeechTranscriber)?, macMic: Bool, live: Bool
) async throws -> CMTime? {
    guard inputOpen() else { return nil }
    guard await AVCaptureDevice.requestAccess(for: .audio) else {
        failAndExit("Allow microphone access for Cloak in System Settings → Privacy & Security → Microphone.", code: 3)
    }
    guard inputOpen() else { return nil }
    let engine = AVAudioEngine()
    let node = engine.inputNode
    if live {
        // Keep listening through a spoken answer. Use the system echo canceller
        // instead of muting the mic, so the listener can interrupt.
        try node.setVoiceProcessingEnabled(true)
        node.voiceProcessingOtherAudioDuckingConfiguration = .init(
            enableAdvancedDucking: false, duckingLevel: .min
        )
        if !macMic, let input = try? AudioHardwareSystem.shared.defaultInputDevice,
           let other = macMicrophone(), input.id != other {
            writeStdout("TRY_BUILTIN\n")
        }
    }
    // This selection lasts one capture. Leave the system default and other apps alone.
    if macMic {
        guard let device = macMicrophone() else { throw InputFailure.noDevice }
        let unit = node.auAudioUnit
        try unit.setDeviceID(device)
        guard unit.deviceID == device else { throw InputFailure.noDevice }
    }
    let native = node.outputFormat(forBus: 0)
    let target: AVAudioFormat?
    if let (_, module) = speech {
        target = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [module], considering: native)
    } else {
        target = AVAudioFormat(standardFormatWithSampleRate: 16_000, channels: 1)
    }
    guard native.channelCount > 0, native.sampleRate > 0,
          let format = target, let converter = AVAudioConverter(from: native, to: format)
    else { throw InputFailure.noDevice }
    // Live voice and TinyASR can receive an unmapped mono channel. Follow the mic meter only for that silent map.
    if (live || speech == nil) && converter.channelMap == [-1] {
        converter.channelMap = [0]
    }
    try await speech?.0.prepareToAnalyze(in: format)
    guard inputOpen() else { return nil }

    let (stream, feed) = AsyncThrowingStream<(AVAudioPCMBuffer, Int, Int), Error>.makeStream(
        bufferingPolicy: .bufferingOldest(80)
    )
    node.installTap(onBus: 0, bufferSize: 2048, format: native) { buffer, _ in
        do {
            guard let next = try convertedInput(buffer, using: converter) else { return }
            let level = micLevel(buffer)
            let pitch = live && level >= 2 ? micPitch(buffer) : 0
            if case .dropped = feed.yield((next, level, pitch)) {
                feed.finish(throwing: InputFailure.overflow)
            }
        } catch {
            feed.finish(throwing: error)
        }
    }
    defer {
        node.removeTap(onBus: 0)
        engine.stop()
        feed.finish()
    }
    engine.prepare()
    guard inputOpen() else { return nil }
    try engine.start()
    let changed = NotificationCenter.default.addObserver(
        forName: .AVAudioEngineConfigurationChange, object: engine, queue: nil
    ) { _ in feed.finish(throwing: InputFailure.interrupted) }
    defer { NotificationCenter.default.removeObserver(changed) }
    DispatchQueue.global(qos: .userInitiated).async {
        while readLine() != nil {}
        engine.stop()
        feed.finish()
    }
    // The first level means the mic is delivering audio. Never write to a pipe on its realtime thread.
    if let (analyzer, _) = speech {
        return try await analyzer.analyzeSequence(stream.map { buffer, level, pitch in
            writeStdout("LEVEL: \(level) \(pitch)\n")
            return AnalyzerInput(buffer: buffer)
        })
    }
    // TinyASR receives mono Float32 samples only on the app's private pipe.
    for try await (buffer, level, pitch) in stream {
        guard let channel = buffer.floatChannelData?[0] else { throw InputFailure.conversion }
        let size = Int(buffer.frameLength) * MemoryLayout<Float>.size
        writeStdout("LEVEL: \(level) \(pitch)\nPCM: \(size)\n")
        try FileHandle.standardOutput.write(contentsOf: Data(bytes: channel, count: size))
    }
    return nil
}

@available(macOS 26, *)
private func transcribe(_ file: URL?, locale: Locale, macMic: Bool, live: Bool) async throws {
    let module = await transcriber(for: locale)
    if live, let code = locale.language.languageCode {
        writeStdout("LANGUAGE: \(code.identifier)\n")
    }
    let analyzer = SpeechAnalyzer(modules: [module])
    let results = Task {
        var finalText = [String]()
        var heardSpeech = false
        for try await event in module.results {
            let part = sanitizeSingleLine(String(event.text.characters))
            if part.isEmpty { continue }
            heardSpeech = true
            if file == nil {
                writeStdout((event.isFinal ? "FINAL: " : "PARTIAL: ") + part + "\n")
            } else if event.isFinal {
                finalText.append(part)
            }
        }
        if !heardSpeech && file == nil {
            if !macMic, let input = try? AudioHardwareSystem.shared.defaultInputDevice,
               let other = macMicrophone(), input.id != other {
                writeStdout("TRY_BUILTIN\n")
            }
            failAndExit("No speech detected.", code: 5)
        }
        return finalText
    }
    do {
        let end: CMTime?
        if let file {
            end = try await analyzer.analyzeSequence(from: AVAudioFile(forReading: file))
        } else {
            end = try await microphone((analyzer, module), macMic: macMic, live: live)
        }
        if let end { try await analyzer.finalizeAndFinish(through: end) }
        else { await analyzer.cancelAndFinishNow() }
        let pieces = try await results.value
        if file != nil {
            guard !pieces.isEmpty else { failAndExit("No speech detected in this file.", code: 5) }
            writeStdout(pieces.joined(separator: " ") + "\n")
        }
    } catch {
        results.cancel()
        await analyzer.cancelAndFinishNow()
        throw error
    }
}

#endif

// Use the installed system voice for a live conversation. Pipe the words
// through stdin so no transcript appears in the process list or on disk.
private final class Reader: NSObject, AVSpeechSynthesizerDelegate {
    func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) {
        exit(0)
    }

    func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) {
        exit(1)
    }
}

private func speak(_ locale: Locale) -> Never {
    let bytes = FileHandle.standardInput.readDataToEndOfFile()
    guard let text = String(data: bytes, encoding: .utf8), !text.isEmpty else {
        failAndExit("There is nothing to read aloud.")
    }
    let utterance = AVSpeechUtterance(string: text)
    utterance.voice = AVSpeechSynthesisVoice(language: locale.identifier(.bcp47))
    let speech = AVSpeechSynthesizer()
    let reader = Reader()
    speech.delegate = reader
    speech.speak(utterance)
    withExtendedLifetime((speech, reader)) { dispatchMain() }
}

private func printUsage() {
    let text = """
        cloak-dictate — Regents Cloak on-device macOS speech helper (zero cloud audio)
        Usage:
          cloak-dictate --speak       Speak text from stdin using an installed Mac voice.
          cloak-dictate --live [--built-in]     Keep listening for follow-ups on macOS 26 or later.
          cloak-dictate --stream [--built-in]   Stream live mic on-device (LEVEL:/PARTIAL:/FINAL: lines)
          cloak-dictate --wav <path>   Transcribe local PCM WAV file on-device
          Add --locale <tag> to choose a language (e.g. fr-FR).
          cloak-dictate --version      Print helper version
        """
    writeStdout("\(text)\n")
}

let args = Array(CommandLine.arguments.dropFirst())
if args.isEmpty || args.contains("--help") || args.contains("-h") {
    printUsage()
    exit(0)
}
if args.contains("--version") {
    writeStdout("cloak-dictate 0.2.0 (macOS on-device Apple Speech)\n")
    exit(0)
}
let audioFile: URL?
var remaining = args.dropFirst()
switch args[0] {
case "--stream", "--live", "--speak":
    guard isPipeOrSocket(STDIN_FILENO) else { failAndExit("Start dictation in Cloak.", code: 64) }
    audioFile = nil
case "--wav":
    guard let path = remaining.popFirst(), !path.isEmpty else { failAndExit("Missing WAV path.", code: 64) }
    audioFile = URL(fileURLWithPath: path)
default:
    failAndExit("Use --live, --stream, --speak, --wav <file> or --help.", code: 64)
}
let macMic = audioFile == nil && remaining.first == "--built-in"
if macMic { remaining.removeFirst() }
let tinyASR = (args[0] == "--live" || args[0] == "--stream") && remaining.first == "--tinyasr"
if tinyASR {
    guard isPipeOrSocket(STDOUT_FILENO) else { failAndExit("Start dictation in Cloak.", code: 64) }
    remaining.removeFirst()
}
let locale: Locale
if remaining.isEmpty {
    locale = .current
} else if remaining.popFirst() == "--locale", let tag = remaining.popFirst(), !tag.isEmpty, remaining.isEmpty {
    locale = Locale(identifier: tag)
} else {
    failAndExit("Expected --locale <language>.", code: 64)
}

if args[0] == "--speak" { speak(locale) }

#if compiler(>=6.2)
if #available(macOS 26, *), tinyASR || SpeechTranscriber.isAvailable {
    Task {
        do {
            if tinyASR {
                if let code = locale.language.languageCode { writeStdout("LANGUAGE: \(code.identifier)\n") }
                _ = try await microphone(nil, macMic: macMic, live: args[0] == "--live")
            } else {
                try await transcribe(audioFile, locale: locale, macMic: macMic, live: args[0] == "--live")
            }
            exit(0)
        } catch InputFailure.interrupted {
            failAndExit("Microphone changed. Check the draft, then try again.")
        } catch InputFailure.noDevice {
            failAndExit("No microphone available. Connect one or type instead.")
        } catch {
            let message = audioFile == nil
                ? "Couldn’t finish dictation. Check the draft."
                : "Couldn’t transcribe this audio on this Mac."
            failAndExit(message)
        }
    }
    dispatchMain()
}
#endif

if tinyASR { failAndExit("TinyASR microphone input needs macOS 26.") }
if args[0] == "--live" { failAndExit("Live Voice needs macOS 26. Hold Control-Shift-Space to dictate.") }
if macMic { failAndExit("This Mac uses the system microphone.", code: 4) }
if let file = audioFile { transcribeWavFile(path: file.path, locale: locale) }
guard inputOpen() else { exit(0) }
ensureSpeechAuthorized()
guard inputOpen() else { exit(0) }
ensureMicrophoneAuthorized()
guard inputOpen() else { exit(0) }
private let session = LiveStreamSession(recognizer: makeOnDeviceRecognizer(locale))
session.start()
withExtendedLifetime(session) {
    RunLoop.main.run()
}
