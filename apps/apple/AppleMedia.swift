import AVFoundation
import CoreGraphics
import ImageIO
import Speech

/// What a Mac and an iPhone do alike for the interface (ADR 0015): a photo from a camera, an image as JPEG, the microphone recorded, speech
/// into words, and words or a recording said aloud. Where each is allowed is each device's to say.
enum AppleMedia {
    static var speechToWords: Bool { SpeechTranscriber.isAvailable }

    // MARK: Seeing

    /// One photo from a camera, once it has set its exposure.
    static func photo(with camera: AVCaptureDevice) async throws -> CGImage {
        let session = AVCaptureSession()
        let output = AVCapturePhotoOutput()
        guard let input = try? AVCaptureDeviceInput(device: camera), session.canAddInput(input), session.canAddOutput(output) else {
            throw failed("Waypoint may not use the camera; allow it in Settings, Privacy & Security, Camera")
        }
        session.addInput(input)
        session.addOutput(output)
        session.startRunning()
        defer { session.stopRunning() }
        // A camera just started sees dark and blurred until it has set its exposure and focus: a moment at least, then until it is done, up
        // to a few seconds.
        let started = ContinuousClock.now
        let settling = { camera.isAdjustingExposure || camera.isAdjustingWhiteBalance || camera.isAdjustingFocus }
        repeat { try await Task.sleep(for: .milliseconds(100)) } while
            ContinuousClock.now - started < .milliseconds(700) || settling() && ContinuousClock.now - started < .seconds(3)
        return try await Photo.take(from: output)
    }

    /// As JPEG, its longest side at most `largest`.
    static func jpeg(_ image: CGImage, largest: UInt32) throws -> Data {
        var image = image
        let longest = max(image.width, image.height)
        if longest > Int(largest) {
            let fit = CGFloat(largest) / CGFloat(longest)
            let (width, height) = (Int(CGFloat(image.width) * fit), Int(CGFloat(image.height) * fit))
            guard let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                          bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { throw failed("the image could not be made smaller") }
            context.interpolationQuality = .high
            context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
            guard let smaller = context.makeImage() else { throw failed("the image could not be made smaller") }
            image = smaller
        }
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(data, "public.jpeg" as CFString, 1, nil) else { throw failed("the image could not be kept") }
        CGImageDestinationAddImage(destination, image, [kCGImageDestinationLossyCompressionQuality: 0.8] as CFDictionary)
        guard CGImageDestinationFinalize(destination) else { throw failed("the image could not be kept") }
        return data as Data
    }

    // MARK: Hearing

    /// The microphone, recorded to `file` for `seconds`: speech quality, mono.
    static func record(to file: URL, seconds: Double, format: RecordingFormat) async throws {
        guard await AVCaptureDevice.requestAccess(for: .audio) else {
            throw failed("Waypoint may not use the microphone; allow it in Settings, Privacy & Security, Microphone")
        }
        #if os(iOS)
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.playAndRecord, mode: .default, options: [.defaultToSpeaker, .allowBluetoothHFP])
        try session.setActive(true)
        defer { try? session.setActive(false, options: .notifyOthersOnDeactivation) }
        #endif
        let recorder = try AVAudioRecorder(url: file, settings: settings(format, rate: 16000, channels: 1))
        guard recorder.record(forDuration: seconds) else { throw failed("the microphone could not be recorded") }
        try await Task.sleep(for: .seconds(seconds))
        while recorder.isRecording { try await Task.sleep(for: .milliseconds(50)) }
    }

    /// What was said in a recording, in words, by this device's own speech recognition.
    static func transcribe(_ file: URL) async throws -> String {
        let transcriber = try await transcriber()
        async let said = transcriber.results.reduce("") { words, result in words + String(result.text.characters) }
        let analyzer = SpeechAnalyzer(modules: [transcriber])
        if let last = try await analyzer.analyzeSequence(from: try AVAudioFile(forReading: file)) {
            try await analyzer.finalizeAndFinish(through: last)
        } else {
            await analyzer.cancelAndFinishNow()
        }
        return try await said.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// This device's speech recognition for its language, its model installed.
    static func transcriber() async throws -> SpeechTranscriber {
        guard SpeechTranscriber.isAvailable, let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale.current) else {
            throw failed("this device cannot turn speech into words in its language")
        }
        let transcriber = SpeechTranscriber(locale: locale, preset: .transcription)
        switch await AssetInventory.status(forModules: [transcriber]) {
        case .installed: break
        case .supported:
            if let request = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) { try await request.downloadAndInstall() }
        default: throw failed("this device is getting its speech recognition for \(locale.identifier); try again in a while")
        }
        return transcriber
    }

    /// Listens to the microphone until nobody follows, saying the words of each phrase as it ends (ADR 0012 decision 6).
    static func listenToMicrophone(_ phrases: Changes) {
        Task {
            do {
                guard await AVCaptureDevice.requestAccess(for: .audio) else {
                    throw failed("Waypoint may not use the microphone; allow it in Settings, Privacy & Security, Microphone")
                }
                #if os(iOS)
                let session = AVAudioSession.sharedInstance()
                try session.setCategory(.playAndRecord, mode: .default, options: [.defaultToSpeaker, .allowBluetoothHFP])
                try session.setActive(true)
                #endif
                let engine = AVAudioEngine()
                let held = Held(engine)
                let listening = try await Listening.start(phrases) {
                    held.value.stop()
                    held.value.inputNode.removeTap(onBus: 0)
                    #if os(iOS)
                    try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
                    #endif
                }
                let input = engine.inputNode
                input.installTap(onBus: 0, bufferSize: 4096, format: input.outputFormat(forBus: 0)) { buffer, _ in listening.feed(buffer) }
                try engine.start()
            } catch {
                _ = phrases.failed(reason: (error as? CapabilityError)?.localizedDescription ?? error.localizedDescription)
            }
        }
    }

    /// A recording's settings.
    static func settings(_ format: RecordingFormat, rate: Double, channels: Int) -> [String: Any] {
        switch format {
        case .wav: [AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: rate, AVNumberOfChannelsKey: channels, AVLinearPCMBitDepthKey: 16,
                    AVLinearPCMIsFloatKey: false, AVLinearPCMIsBigEndianKey: false]
        case .m4a: [AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: rate, AVNumberOfChannelsKey: channels, AVEncoderBitRateKey: 64000 * channels]
        }
    }

    // MARK: Speaking

    /// Words in this device's own voice, or a recording, played to the end.
    @MainActor static func speak(_ what: Saying) async throws {
        #if os(iOS)
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.playback, mode: .spokenAudio)
        try session.setActive(true)
        defer { try? session.setActive(false, options: .notifyOthersOnDeactivation) }
        #endif
        switch what {
        case .words(let words): await Voice.shared.say(words)
        case .recording(let data, _):
            let player = try AVAudioPlayer(data: data)
            guard player.play() else { throw failed("this device could not play that recording") }
            while player.isPlaying { try await Task.sleep(for: .milliseconds(100)) }
        }
    }
}

/// The photo a capture gives.
private final class Photo: NSObject, AVCapturePhotoCaptureDelegate, @unchecked Sendable {
    private var taken: CheckedContinuation<CGImage, any Error>?

    static func take(from output: AVCapturePhotoOutput) async throws -> CGImage {
        let photo = Photo()
        return try await withCheckedThrowingContinuation { going in
            photo.taken = going
            output.capturePhoto(with: AVCapturePhotoSettings(format: [AVVideoCodecKey: AVVideoCodecType.jpeg]), delegate: photo)
        }
    }

    func photoOutput(_: AVCapturePhotoOutput, didFinishProcessingPhoto photo: AVCapturePhoto, error: (any Error)?) {
        if let error { taken?.resume(throwing: error) } else if let image = photo.cgImageRepresentation() { taken?.resume(returning: image) } else {
            taken?.resume(throwing: failed("the camera gave no image"))
        }
        taken = nil
    }
}

/// This device's own voice.
@MainActor private final class Voice: NSObject, AVSpeechSynthesizerDelegate {
    static let shared = Voice()
    private let synthesizer = AVSpeechSynthesizer()
    private var done: [CheckedContinuation<Void, Never>] = []

    override init() {
        super.init()
        synthesizer.delegate = self
    }

    func say(_ words: String) async {
        await withCheckedContinuation { going in
            done.append(going)
            synthesizer.speak(AVSpeechUtterance(string: words))
        }
    }

    nonisolated func speechSynthesizer(_: AVSpeechSynthesizer, didFinish _: AVSpeechUtterance) { Task { @MainActor in self.finished() } }
    nonisolated func speechSynthesizer(_: AVSpeechSynthesizer, didCancel _: AVSpeechUtterance) { Task { @MainActor in self.finished() } }
    private func finished() { if !done.isEmpty { done.removeFirst().resume() } }
}

/// Something used from one thread at a time, only ever stopped from another once it is done: an audio engine, a capture stream.
final class Held<Value>: @unchecked Sendable {
    let value: Value
    init(_ value: Value) { self.value = value }
}

/// Speech heard as it comes, given to this device's speech recognition, each phrase's words said as it ends, until nobody follows.
final class Listening: @unchecked Sendable {
    /// How many listen now: a device keeps running for them.
    nonisolated(unsafe) static var now = 0
    private let input: AsyncStream<AnalyzerInput>.Continuation
    private let format: AVAudioFormat
    private let phrases: Changes
    private let stopping: @Sendable () -> Void
    private let lock = NSLock()
    private var converter: AVAudioConverter?
    private var stopped = false

    private init(input: AsyncStream<AnalyzerInput>.Continuation, format: AVAudioFormat, phrases: Changes, stopping: @escaping @Sendable () -> Void) {
        (self.input, self.format, self.phrases, self.stopping) = (input, format, phrases, stopping)
    }

    /// Begins. `stopping` lets go of what feeds it, once nobody follows or it cannot go on.
    static func start(_ phrases: Changes, stopping: @escaping @Sendable () -> Void) async throws -> Listening {
        let transcriber = try await AppleMedia.transcriber()
        let analyzer = SpeechAnalyzer(modules: [transcriber])
        guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber]) else { throw failed("speech recognition takes no audio here") }
        let (stream, input) = AsyncStream<AnalyzerInput>.makeStream()
        let listening = Listening(input: input, format: format, phrases: phrases, stopping: stopping)
        try await analyzer.start(inputSequence: stream)
        Task {
            do {
                for try await result in transcriber.results {
                    let words = String(result.text.characters).trimmingCharacters(in: .whitespacesAndNewlines)
                    if !words.isEmpty, !phrases.said(answer: words) { break }
                }
            } catch { _ = phrases.failed(reason: error.localizedDescription) }
            listening.stop()
            await analyzer.cancelAndFinishNow()
        }
        Self.lock.withLock { now += 1 }
        return listening
    }

    private static let lock = NSLock()

    /// Some sound, as it comes: given on, unless nobody follows any more.
    func feed(_ buffer: AVAudioPCMBuffer) {
        guard phrases.followed() else { return stop() }
        lock.withLock {
            guard !stopped else { return }
            if converter?.inputFormat != buffer.format { converter = AVAudioConverter(from: buffer.format, to: format) }
            guard let converter else { return }
            let capacity = AVAudioFrameCount((Double(buffer.frameLength) * format.sampleRate / buffer.format.sampleRate).rounded(.up)) + 16
            guard let out = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: capacity) else { return }
            var given = false
            var problem: NSError?
            converter.convert(to: out, error: &problem) { _, status in
                if given { status.pointee = .noDataNow; return nil }
                given = true
                status.pointee = .haveData
                return buffer
            }
            if problem == nil, out.frameLength > 0 { input.yield(AnalyzerInput(buffer: out)) }
        }
    }

    func stop() {
        let first = lock.withLock { () -> Bool in
            defer { stopped = true }
            return !stopped
        }
        guard first else { return }
        input.finish()
        stopping()
        Self.lock.withLock { Self.now -= 1 }
    }
}
