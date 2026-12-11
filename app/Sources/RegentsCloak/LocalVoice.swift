import AppKit
import AVFoundation
import CloakChat
import CloakSupervisor
import FluidAudio
import NaturalLanguage
import Observation
import os
import Speech
import SwiftUI

/// On-device Local Voice for Cloak (macOS 26+): `SpeechAnalyzer` dictation and local read-aloud.
@MainActor
@Observable
final class LocalVoice: NSObject, AVSpeechSynthesizerDelegate {
    enum SettingsPane: Equatable, Sendable {
        case microphone, keyboardDictation
        var buttonTitle: String { self == .microphone ? "Open Microphone Settings…" : "Open Keyboard Settings…" }
        var url: URL? {
            URL(string: self == .microphone
                ? "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
                : "x-apple.systempreferences:com.apple.Keyboard-Settings.extension")
        }
    }

    enum PublicState: Equatable {
        case idle, starting, downloading, listening, speaking(UUID), error(String, settingsPane: SettingsPane?)
    }

    private final class ListeningSession {
        let token: UUID; let audioEngine: AVAudioEngine; let analyzer: SpeechAnalyzer
        let inputContinuation: AsyncStream<AnalyzerInput>.Continuation
        var resultsTask: Task<Void, Never>?; var configObserver: NSObjectProtocol?
        var prefixText: String; var finalizedText = ""; var lastEmittedDraft: String
        let onTranscript: (String) -> Void; let currentDraft: () -> String

        init(token: UUID, audioEngine: AVAudioEngine, analyzer: SpeechAnalyzer, inputContinuation: AsyncStream<AnalyzerInput>.Continuation, prefixText: String, currentDraft: @escaping () -> String, onTranscript: @escaping (String) -> Void) {
            self.token = token; self.audioEngine = audioEngine; self.analyzer = analyzer
            self.inputContinuation = inputContinuation; self.prefixText = prefixText
            self.lastEmittedDraft = prefixText; self.currentDraft = currentDraft; self.onTranscript = onTranscript
        }

        @MainActor func teardown() {
            if let observer = configObserver { NotificationCenter.default.removeObserver(observer); configObserver = nil }
            audioEngine.inputNode.removeTap(onBus: 0); audioEngine.stop(); inputContinuation.finish()
            resultsTask?.cancel(); resultsTask = nil
            let activeAnalyzer = analyzer
            Task { await activeAnalyzer.cancelAndFinishNow() }
        }
    }

    private enum Phase {
        case idle
        case starting(token: UUID, setupTask: Task<Void, Never>)
        case downloading(token: UUID, setupTask: Task<Void, Never>, progress: Progress)
        case listening(ListeningSession)
        case speaking(turnID: UUID, utteranceID: ObjectIdentifier)
        case speakingWithModel(turnID: UUID, SpeechPlayback)
        case error(String, settingsPane: SettingsPane?)
    }

    @MainActor
    private final class SpeechPlayback {
        let engine = AVAudioEngine(); let player = AVAudioPlayerNode(); var task: Task<Void, Never>?
        func stop() { task?.cancel(); player.stop(); engine.stop() }
    }

    static let modelDownload: ModelDownload? = Launch.manifest.localVoice.map {
        let dl = ModelDownload(model: $0, manifest: Launch.manifest, layout: Launch.layout)
        dl.policyProvider = { (AppSettings.standard.securityProfile.rawValue, AppSettings.standard.offlineSessionEnforced) }
        return dl
    }
    @ObservationIgnored private var supertonic: (model: Supertonic3Manager, style: Supertonic3VoiceStyle)?
    @ObservationIgnored private var supertonicIdleTask: Task<Void, Never>?

    @ObservationIgnored private var phase: Phase = .idle
    private(set) var state: PublicState = .idle
    private(set) var level: Float = 0

    var isListening: Bool { switch state { case .starting, .downloading, .listening: true; default: false } }
    var speakingTurn: UUID? { if case .speaking(let turnID) = state { return turnID }; return nil }
    var isActive: Bool { switch state { case .starting, .downloading, .listening, .speaking: true; default: false } }
    var statusTitle: String {
        switch state {
        case .starting: "Starting microphone…"
        case .downloading: "Downloading Apple speech model…"
        case .listening: "Listening on this Mac…"
        case .idle, .speaking, .error: ""
        }
    }
    var errorInfo: (message: String, settingsPane: SettingsPane?)? {
        if case .error(let message, let pane) = state { return (message, pane) }; return nil
    }

    @ObservationIgnored private var madeSynthesizer: AVSpeechSynthesizer?
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "voice")

    private func ensureSynthesizer() -> AVSpeechSynthesizer {
        if let madeSynthesizer { return madeSynthesizer }
        let synth = AVSpeechSynthesizer(); synth.delegate = self; madeSynthesizer = synth; return synth
    }

    override init() { super.init() }

    private func transition(to next: Phase, preservingSetupTask: Bool = false) {
        switch phase {
        case .idle, .error: break
        case .starting(_, let task): if !preservingSetupTask { task.cancel() }
        case .downloading(_, let task, let progress): if !preservingSetupTask { progress.cancel(); task.cancel() }
        case .listening(let session): session.teardown()
        case .speaking: if let madeSynthesizer, madeSynthesizer.isSpeaking { madeSynthesizer.stopSpeaking(at: .immediate) }
        case .speakingWithModel(_, let playback): playback.stop()
        }
        phase = next
        switch next {
        case .idle: level = 0; state = .idle; scheduleSupertonicIdleUnload()
        case .starting: level = 0; state = .starting
        case .downloading: level = 0; state = .downloading
        case .listening: state = .listening
        case .speaking(let turnID, _), .speakingWithModel(let turnID, _):
            supertonicIdleTask?.cancel(); supertonicIdleTask = nil; level = 0; state = .speaking(turnID)
        case .error(let message, let pane):
            level = 0; state = .error(message, settingsPane: pane); scheduleSupertonicIdleUnload()
        }
    }

    /// Releases Supertonic 3 CoreML/Neural Engine buffers (~180–350 MB) after 60s of idle playback.
    private func scheduleSupertonicIdleUnload() {
        guard supertonic != nil else { return }
        supertonicIdleTask?.cancel()
        supertonicIdleTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(60))
            guard let self, !Task.isCancelled else { return }
            if case .speakingWithModel = self.phase { return }
            self.supertonic = nil
            self.supertonicIdleTask = nil
        }
    }

    private func isCurrentDictation(_ token: UUID) -> Bool {
        switch phase {
        case .starting(let cur, _), .downloading(let cur, _, _): cur == token
        case .listening(let session): session.token == token
        default: false
        }
    }

    func dismissError() { if case .error = phase { transition(to: .idle) } }
    func openSettings(_ pane: SettingsPane) { if let url = pane.url { NSWorkspace.shared.open(url) } }

    func toggleDictation(currentDraft: @escaping () -> String, onUpdate: @escaping (String) -> Void) {
        if isListening { stopDictation() } else { startDictation(currentDraft: currentDraft, onUpdate: onUpdate) }
    }

    func startDictation(currentDraft: @escaping () -> String, onUpdate: @escaping (String) -> Void) {
        let token = UUID(), initialPrefix = currentDraft()
        let task = Task { @MainActor [weak self] in
            guard let self, self.isCurrentDictation(token) else { return }
            let micGranted = await Self.requestMicrophoneAuthorization()
            guard self.isCurrentDictation(token) else { return }
            guard micGranted else {
                self.transition(to: .error("Allow Microphone access for Cloak in System Settings to use Local Voice.", settingsPane: .microphone), preservingSetupTask: true); return
            }
            guard SpeechTranscriber.isAvailable else {
                self.transition(to: .error("Transcription isn't available on this Mac. Check Dictation in Keyboard settings.", settingsPane: .keyboardDictation), preservingSetupTask: true); return
            }
            let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale.current) ?? Locale(identifier: "en-US")
            guard self.isCurrentDictation(token) else { return }
            do {
                let reserved = await AssetInventory.reservedLocales
                if !reserved.contains(where: { $0.identifier == locale.identifier }) { _ = try await AssetInventory.reserve(locale: locale) }
            } catch { self.logger.notice("locale reserve notice for \(locale.identifier, privacy: .public): \(String(describing: error), privacy: .public)") }
            guard self.isCurrentDictation(token) else { return }

            let transcriber = SpeechTranscriber(locale: locale, preset: .progressiveTranscription)
            do {
                if let installer = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
                    guard self.isCurrentDictation(token), case .starting(_, let runningTask) = self.phase else { return }
                    self.transition(to: .downloading(token: token, setupTask: runningTask, progress: installer.progress), preservingSetupTask: true)
                    try await installer.downloadAndInstall()
                }
            } catch is CancellationError { return } catch {
                guard self.isCurrentDictation(token) else { return }
                self.logger.error("speech asset install failed: \(String(describing: error), privacy: .public)")
                self.transition(to: .error("Could not install Apple's speech model for \(locale.identifier).", settingsPane: .keyboardDictation), preservingSetupTask: true); return
            }
            guard self.isCurrentDictation(token) else { return }

            let engine = AVAudioEngine(), inputNode = engine.inputNode, inputFormat = inputNode.outputFormat(forBus: 0)
            guard inputFormat.sampleRate > 0, inputFormat.channelCount > 0 else {
                self.transition(to: .error("No active microphone input was found on this Mac.", settingsPane: .microphone), preservingSetupTask: true); return
            }
            let targetFormat = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber], considering: inputFormat) ?? inputFormat
            guard self.isCurrentDictation(token) else { return }
            let converter = inputFormat != targetFormat ? AVAudioConverter(from: inputFormat, to: targetFormat) : nil
            let (stream, continuation) = AsyncStream<AnalyzerInput>.makeStream()
            let analyzer = SpeechAnalyzer(modules: [transcriber])
            do { try await analyzer.prepareToAnalyze(in: targetFormat); try await analyzer.start(inputSequence: stream) } catch {
                continuation.finish(); await analyzer.cancelAndFinishNow()
                guard self.isCurrentDictation(token) else { return }
                self.logger.error("speech analyzer start failed: \(String(describing: error), privacy: .public)")
                self.transition(to: .error("Could not start speech recognition on this Mac.", settingsPane: nil), preservingSetupTask: true); return
            }
            guard self.isCurrentDictation(token) else { continuation.finish(); await analyzer.cancelAndFinishNow(); return }

            let session = ListeningSession(token: token, audioEngine: engine, analyzer: analyzer, inputContinuation: continuation, prefixText: initialPrefix, currentDraft: currentDraft, onTranscript: onUpdate)
            session.configObserver = NotificationCenter.default.addObserver(forName: .AVAudioEngineConfigurationChange, object: engine, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { guard let self, self.isCurrentDictation(token) else { return }; self.transition(to: .idle) }
            }
            let levelUpdate: @Sendable (Float) -> Void = { [weak self] rms in
                Task { @MainActor [weak self] in
                    guard let self, case .listening(let active) = self.phase, active.token == token else { return }
                    self.level = (self.level * 0.65) + (rms * 0.35)
                }
            }
            let sendableConverter = UncheckedSendableBox(converter), sendableTargetFormat = UncheckedSendableBox(targetFormat)
            inputNode.removeTap(onBus: 0)
            inputNode.installTap(onBus: 0, bufferSize: 2048, format: inputFormat) { buffer, _ in
                levelUpdate(Self.normalizedLevel(buffer))
                if let converted = Self.convert(buffer, using: sendableConverter.value, to: sendableTargetFormat.value) { continuation.yield(AnalyzerInput(buffer: converted)) }
            }
            session.resultsTask = Task { [weak self] in
                do {
                    for try await result in transcriber.results {
                        let chunk = String(result.text.characters), isFinal = result.isFinal
                        await MainActor.run {
                            guard let self, case .listening(let active) = self.phase, active.token == token else { return }
                            let liveDraft = active.currentDraft()
                            if liveDraft != active.lastEmittedDraft { active.prefixText = liveDraft; active.finalizedText = "" }
                            let combined = VoiceText.merge(prefix: active.finalizedText, transcript: chunk)
                            if isFinal { active.finalizedText = combined }
                            let merged = VoiceText.merge(prefix: active.prefixText, transcript: combined)
                            active.lastEmittedDraft = merged; active.onTranscript(merged)
                        }
                    }
                    await MainActor.run { guard let self, self.isCurrentDictation(token) else { return }; self.transition(to: .idle) }
                } catch is CancellationError {} catch {
                    await MainActor.run {
                        guard let self, self.isCurrentDictation(token) else { return }
                        self.logger.notice("dictation ended: \(String(describing: error), privacy: .public)"); self.transition(to: .idle)
                    }
                }
            }
            engine.prepare()
            do { try engine.start() } catch {
                session.teardown()
                guard self.isCurrentDictation(token) else { return }
                self.logger.error("audio engine start failed: \(String(describing: error), privacy: .public)")
                self.transition(to: .error("Could not start the microphone on this Mac.", settingsPane: .microphone), preservingSetupTask: true); return
            }
            self.transition(to: .listening(session), preservingSetupTask: true)
        }
        transition(to: .starting(token: token, setupTask: task))
    }

    func stopDictation() { if isListening { transition(to: .idle) } }
    func toggleSpeak(_ text: String, turnID: UUID) { if speakingTurn == turnID { stopSpeaking() } else { speak(text, turnID: turnID) } }

    func speak(_ text: String, turnID: UUID) {
        let spoken = VoiceText.spoken(from: text)
        guard !spoken.isEmpty else { stopSpeaking(); return }
        if AppSettings.standard.localUseDownloadedVoice, Self.replyLanguage(spoken) == "en" { speakWithDownloadedVoice(spoken, turnID: turnID); return }
        let utterance = AVSpeechUtterance(string: spoken)
        utterance.voice = Self.preferredOfflineVoice(for: spoken)
        utterance.rate = min(AVSpeechUtteranceMaximumSpeechRate, AVSpeechUtteranceDefaultSpeechRate + 0.0875)
        transition(to: .speaking(turnID: turnID, utteranceID: ObjectIdentifier(utterance)))
        ensureSynthesizer().speak(utterance)
    }

    func stopSpeaking() { if speakingTurn != nil { transition(to: .idle) } }

    private func speakWithDownloadedVoice(_ text: String, turnID: UUID) {
        let playback = SpeechPlayback()
        transition(to: .speakingWithModel(turnID: turnID, playback))
        playback.task = Task { [weak self, weak playback] in
            guard let self, let playback, self.isCurrentPlayback(playback), !Task.isCancelled else { return }
            do {
                guard let download = Self.modelDownload, download.state == .installed else {
                    transition(to: .error("Download Supertonic 3 in Local Voice settings to use it.", settingsPane: nil)); return
                }
                let directory = Launch.layout.model(download.model)
                let voice: (model: Supertonic3Manager, style: Supertonic3VoiceStyle)
                if let supertonic { voice = supertonic } else {
                    guard try await download.installedFilesMatchPins() else {
                        if isCurrentPlayback(playback) { transition(to: .error("The downloaded voice files changed. Download Supertonic 3 again in Local Voice settings.", settingsPane: nil)) }
                        return
                    }
                    try Task.checkCancellation(); ModelHub.offlineMode = true
                    let model = Supertonic3Manager(directory: directory, computeUnits: .cpuAndNeuralEngine, vectorEstimator: .aneBucketed(.int4))
                    try await model.initialize(); try Task.checkCancellation()
                    let style = try Supertonic3VoiceStyle.load(from: directory.appending(path: "supertonic-3/voice_styles/F1.json"))
                    voice = (model, style); supertonic = voice
                }
                let (samples, _) = try await voice.model.synthesize(text: text, language: "en", style: voice.style, speed: 1.5)
                try Task.checkCancellation(); guard isCurrentPlayback(playback) else { return }
                guard !samples.isEmpty,
                      let format = AVAudioFormat(standardFormatWithSampleRate: Double(Supertonic3Constants.sampleRate), channels: 1),
                      let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(samples.count)),
                      let channel = buffer.floatChannelData?[0]
                else { throw CocoaError(.fileReadCorruptFile) }
                buffer.frameLength = AVAudioFrameCount(samples.count)
                samples.withUnsafeBufferPointer { if let start = $0.baseAddress { channel.update(from: start, count: $0.count) } }
                playback.engine.attach(playback.player)
                playback.engine.connect(playback.player, to: playback.engine.mainMixerNode, format: format)
                try playback.engine.start()
                playback.player.scheduleBuffer(buffer, completionCallbackType: .dataPlayedBack) { [weak self, weak playback] _ in
                    Task { @MainActor in guard let self, let playback, self.isCurrentPlayback(playback) else { return }; self.transition(to: .idle) }
                }
                playback.player.play()
            } catch {
                if isCurrentPlayback(playback) && !Task.isCancelled {
                    let failure = error as NSError
                    logger.error("Offline voice playback failed (\(failure.domain, privacy: .public), \(failure.code, privacy: .public)).")
                    transition(to: .error("Supertonic 3 couldn’t read this reply. Check the downloaded voice in Local Voice settings.", settingsPane: nil))
                }
            }
        }
    }

    private func isCurrentPlayback(_ playback: SpeechPlayback) -> Bool {
        if case .speakingWithModel(_, let active) = phase { return playback === active }; return false
    }

    func stopAll() { if case .idle = phase { return }; transition(to: .idle) }

    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) { finishUtterance(ObjectIdentifier(utterance)) }
    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) { finishUtterance(ObjectIdentifier(utterance)) }
    private nonisolated func finishUtterance(_ id: ObjectIdentifier) {
        Task { @MainActor [weak self] in
            guard let self, case .speaking(_, let activeID) = self.phase, activeID == id else { return }
            self.transition(to: .idle)
        }
    }

    private static func replyLanguage(_ text: String) -> String {
        let recognized = text.count >= 40 ? NLLanguageRecognizer.dominantLanguage(for: text)?.rawValue : nil
        return recognized.flatMap { Locale.Language(identifier: $0).languageCode?.identifier } ?? Locale.current.language.languageCode?.identifier ?? "en"
    }

    static func preferredOfflineVoice(for text: String = "") -> AVSpeechSynthesisVoice? {
        let locale = Locale.current, localLanguage = locale.language.languageCode?.identifier ?? "en"
        let recognized = text.count >= 40 ? NLLanguageRecognizer.dominantLanguage(for: text)?.rawValue : nil
        let language = recognized.flatMap { Locale.Language(identifier: $0).languageCode?.identifier } ?? localLanguage
        let tag = language == localLanguage ? locale.identifier.replacingOccurrences(of: "_", with: "-") : recognized ?? language
        let matching = AVSpeechSynthesisVoice.speechVoices().filter { Locale.Language(identifier: $0.language).languageCode?.identifier == language }
        for quality: AVSpeechSynthesisVoiceQuality in [.premium, .enhanced] {
            let voices = matching.filter { $0.quality == quality }
            if let voice = voices.first(where: { $0.language.caseInsensitiveCompare(tag) == .orderedSame }) ?? voices.first { return voice }
        }
        return AVSpeechSynthesisVoice(language: tag) ?? AVSpeechSynthesisVoice(language: localLanguage)
    }

    private static func requestMicrophoneAuthorization() async -> Bool {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: true
        case .notDetermined: await AVCaptureDevice.requestAccess(for: .audio)
        default: false
        }
    }

    private nonisolated static func convert(_ buffer: AVAudioPCMBuffer, using converter: AVAudioConverter?, to targetFormat: AVAudioFormat) -> AVAudioPCMBuffer? {
        guard let converter else { return copyPCMBuffer(buffer) }
        let outFrames = max(1, AVAudioFrameCount(ceil(Double(buffer.frameLength) * targetFormat.sampleRate / buffer.format.sampleRate)) + 64)
        guard let output = AVAudioPCMBuffer(pcmFormat: targetFormat, frameCapacity: outFrames) else { return nil }
        var consumed = false; var error: NSError?
        converter.convert(to: output, error: &error) { _, outStatus in
            if consumed { outStatus.pointee = .noDataNow; return nil }
            consumed = true; outStatus.pointee = .haveData; return buffer
        }
        return (error == nil && output.frameLength > 0) ? output : nil
    }

    private nonisolated static func copyPCMBuffer(_ buffer: AVAudioPCMBuffer) -> AVAudioPCMBuffer? {
        let frames = Int(buffer.frameLength)
        guard frames > 0, let copy = AVAudioPCMBuffer(pcmFormat: buffer.format, frameCapacity: buffer.frameLength) else { return nil }
        copy.frameLength = buffer.frameLength
        let channels = Int(buffer.format.channelCount)
        let count = buffer.format.isInterleaved ? 1 : channels
        let samples = buffer.format.isInterleaved ? (frames * channels) : frames
        if let src = buffer.floatChannelData, let dst = copy.floatChannelData { for i in 0..<count { dst[i].update(from: src[i], count: samples) }; return copy }
        if let src = buffer.int16ChannelData, let dst = copy.int16ChannelData { for i in 0..<count { dst[i].update(from: src[i], count: samples) }; return copy }
        if let src = buffer.int32ChannelData, let dst = copy.int32ChannelData { for i in 0..<count { dst[i].update(from: src[i], count: samples) }; return copy }
        return nil
    }

    private nonisolated static func normalizedLevel(_ buffer: AVAudioPCMBuffer) -> Float {
        let count = Int(buffer.frameLength)
        guard count > 0 else { return 0 }
        var sum: Float = 0
        if let ch = buffer.floatChannelData?[0] { for i in 0..<count { sum += ch[i] * ch[i] } }
        else if let ch = buffer.int16ChannelData?[0] { let s: Float = 1.0 / Float(Int16.max); for i in 0..<count { let v = Float(ch[i]) * s; sum += v * v } }
        else { return 0 }
        return min(1, max(0, (sqrt(sum / Float(count)) - 0.004) / 0.12))
    }
}

private struct UncheckedSendableBox<T>: @unchecked Sendable { let value: T; init(_ value: T) { self.value = value } }

struct VoiceMicButton: View {
    let voice: LocalVoice; let action: () -> Void
    @ScaledMetric(relativeTo: .body) private var side: CGFloat = 28
    var body: some View {
        let listening = voice.isListening
        Button(action: action) {
            Image(systemName: listening ? "stop.fill" : "mic")
                .font((listening ? Font.subheadline : .body).weight(.semibold))
                .foregroundStyle(listening ? .white : .secondary)
                .frame(width: side, height: side)
                .background(Circle().fill(listening ? Color.red : Color.primary.opacity(0.06)))
                .overlay(Circle().strokeBorder(listening ? Color.red.opacity(0.4) : Color.primary.opacity(0.08), lineWidth: listening ? 1.5 : 0.75)
                    .scaleEffect(listening ? CGFloat(1.0 + Double(voice.level) * 0.25) : 1.0)
                    .animation(.easeOut(duration: 0.08), value: voice.level))
                .contentShape(Circle())
        }
        .buttonStyle(.tactile(Circle(), pressScale: 0.92, hoverOpacity: 0.08))
        .tip(listening ? "Stop dictation (⌘⇧D)" : "Dictate on this Mac (⌘⇧D)")
        .accessibilityLabel(listening ? "Stop dictation" : "Dictate on this Mac")
    }
}

struct VoiceSpeakButton: View {
    let voice: LocalVoice; let turnID: UUID; let text: String
    @ScaledMetric(relativeTo: .caption) private var side: CGFloat = 22
    var body: some View {
        let speaking = voice.speakingTurn == turnID
        Button { voice.toggleSpeak(text, turnID: turnID) } label: {
            Label(speaking ? "Stop reading" : "Read aloud", systemImage: speaking ? "stop.circle.fill" : "speaker.wave.2")
                .labelStyle(.iconOnly).font(.caption.weight(.medium))
                .foregroundStyle(speaking ? Color.accentColor : Color.secondary)
                .frame(width: side, height: side).contentShape(.rect)
        }
        .buttonStyle(.tactile(Circle(), pressScale: 0.92))
        .tip(speaking ? "Stop reading" : "Read aloud on this Mac")
        .accessibilityLabel(speaking ? "Stop reading aloud" : "Read answer aloud")
    }
}

struct VoiceLevelBars: View {
    let level: Float
    private let weights: [Float] = [0.55, 1.0, 0.8, 0.45]
    var body: some View {
        HStack(spacing: 2) {
            ForEach(0..<weights.count, id: \.self) { i in
                Capsule().fill(Color.red).frame(width: 2.5, height: max(3, CGFloat(3 + level * 11 * weights[i])))
                    .animation(.easeOut(duration: 0.08), value: level)
            }
        }.frame(height: 14).accessibilityHidden(true)
    }
}
