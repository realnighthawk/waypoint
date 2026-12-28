import AppKit
import AVFoundation
import ScreenCaptureKit
import Speech

/// This Mac's cameras, screen, microphone, sound and speaker, as the interface drives them (ADR 0015). What it has is said as facts; the
/// core decides what the tools are, and checks what they are asked.
enum MacHardware {
    /// The cameras, the display, windows, the microphone, apps' and the system's sound, the speaker and the screen, as far as macOS lets
    /// Waypoint have them. One refused in System Settings is not there; one never asked for is, and macOS asks the person the first time.
    static func endpoints() -> (sees: [Endpoint], hears: [Endpoint], speaks: [Endpoint], shows: [Endpoint]) {
        var sees: [Endpoint] = []
        if usable(.video) {
            let cameras = Self.cameras()
            sees += cameras.map { Endpoint(kind: .camera, name: cameras.count > 1 ? cameraName($0) : nil, onlyWhileOpen: false) }
        }
        // Screen recording, by ScreenCaptureKit: macOS asks the first time, and says no after.
        sees += [Endpoint(kind: .display, name: nil, onlyWhileOpen: false), Endpoint(kind: .window, name: nil, onlyWhileOpen: false)]
        var hears: [Endpoint] = []
        if usable(.audio), AVCaptureDevice.default(for: .audio) != nil { hears.append(Endpoint(kind: .microphone, name: nil, onlyWhileOpen: false)) }
        hears += [Endpoint(kind: .appSound, name: nil, onlyWhileOpen: false), Endpoint(kind: .systemSound, name: nil, onlyWhileOpen: false)]
        return (sees, hears, [Endpoint(kind: .speaker, name: nil, onlyWhileOpen: false)], [Endpoint(kind: .display, name: nil, onlyWhileOpen: false)])
    }

    static var speechToWords: Bool { SpeechTranscriber.isAvailable }

    private static func usable(_ media: AVMediaType) -> Bool { ![.denied, .restricted].contains(AVCaptureDevice.authorizationStatus(for: media)) }

    private static func cameras() -> [AVCaptureDevice] {
        AVCaptureDevice.DiscoverySession(deviceTypes: [.builtInWideAngleCamera, .external, .continuityCamera], mediaType: .video, position: .unspecified).devices
    }

    /// As an agent names it: `camera.facetime-hd-camera`.
    private static func cameraName(_ camera: AVCaptureDevice) -> String { deviceId(name: camera.localizedName) ?? camera.uniqueID }

    // MARK: Seeing

    static func see(_ source: Endpoint, app: InterfaceApp?, largest: UInt32) async throws -> Data {
        switch source.kind {
        case .camera:
            let cameras = cameras()
            guard let camera = source.name.map({ name in cameras.first { cameraName($0) == name } }) ?? cameras.first else { throw failed("that camera is not on this Mac now") }
            return try jpeg(try await Photo.take(with: camera), largest: largest)
        case .display, .window:
            let content = try await shareable()
            let filter: SCContentFilter
            if source.kind == .window {
                guard let app else { throw failed("which app's window") }
                let windows = content.windows.filter { $0.owningApplication?.bundleIdentifier == app.id && $0.isOnScreen && $0.windowLayer == 0 }
                guard let window = windows.max(by: { $0.frame.width * $0.frame.height < $1.frame.width * $1.frame.height }) else {
                    throw failed("\(app.name) shows no window")
                }
                filter = SCContentFilter(desktopIndependentWindow: window)
            } else {
                guard let display = content.displays.first(where: { $0.displayID == CGMainDisplayID() }) ?? content.displays.first else { throw failed("this Mac shows no display") }
                filter = SCContentFilter(display: display, excludingWindows: [])
            }
            let configuration = SCStreamConfiguration()
            let size = filter.contentRect.size, scale = CGFloat(filter.pointPixelScale)
            let fit = min(1, CGFloat(largest) / max(size.width * scale, size.height * scale))
            (configuration.width, configuration.height) = (Int(size.width * scale * fit), Int(size.height * scale * fit))
            configuration.showsCursor = false
            let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: configuration)
            return try jpeg(image, largest: largest)
        default: throw failed("this Mac does not see from that")
        }
    }

    private static func shareable() async throws -> SCShareableContent {
        do { return try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true) } catch {
            throw failed("Waypoint may not record this Mac's screen; allow it in System Settings, Privacy & Security, Screen & System Audio Recording")
        }
    }

    /// As JPEG, its longest side at most `largest`.
    private static func jpeg(_ image: CGImage, largest: UInt32) throws -> Data {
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

    static func hear(_ source: Endpoint, app: InterfaceApp?, seconds: Double, recording: RecordingFormat?, words: Bool) async throws -> Heard {
        let file = FileManager.default.temporaryDirectory.appending(path: "waypoint-\(UUID().uuidString).\(recording == .m4a ? "m4a" : "wav")")
        defer { try? FileManager.default.removeItem(at: file) }
        // Words are made from a recording too; then the recording is given only if it was asked for.
        let format = recording ?? .wav
        switch source.kind {
        case .microphone: try await Microphone.record(to: file, seconds: seconds, format: format)
        case .appSound, .systemSound:
            let content = try await shareable()
            guard let display = content.displays.first(where: { $0.displayID == CGMainDisplayID() }) ?? content.displays.first else { throw failed("this Mac shows no display") }
            let filter: SCContentFilter
            if source.kind == .appSound {
                guard let app, let playing = content.applications.first(where: { $0.bundleIdentifier == app.id }) else { throw failed("\(app?.name ?? "that app") is not open") }
                filter = SCContentFilter(display: display, including: [playing], exceptingWindows: [])
            } else {
                filter = SCContentFilter(display: display, excludingApplications: [], exceptingWindows: [])
            }
            try await Sound.record(filter, to: file, seconds: seconds, format: format)
        default: throw failed("this Mac does not hear from that")
        }
        let said = words ? try await transcribe(file) : nil
        return Heard(recording: recording == nil ? nil : try Data(contentsOf: file), words: said)
    }

    /// What was said in a recording, in words, by this Mac's own speech recognition.
    private static func transcribe(_ file: URL) async throws -> String {
        guard SpeechTranscriber.isAvailable, let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale.current) else {
            throw failed("this Mac cannot turn speech into words in its language")
        }
        let transcriber = SpeechTranscriber(locale: locale, preset: .transcription)
        switch await AssetInventory.status(forModules: [transcriber]) {
        case .installed: break
        case .supported:
            if let request = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) { try await request.downloadAndInstall() }
        default: throw failed("this Mac is getting its speech recognition for \(locale.identifier); try again in a while")
        }
        async let said = transcriber.results.reduce("") { words, result in words + String(result.text.characters) }
        let analyzer = SpeechAnalyzer(modules: [transcriber])
        if let last = try await analyzer.analyzeSequence(from: try AVAudioFile(forReading: file)) {
            try await analyzer.finalizeAndFinish(through: last)
        } else {
            await analyzer.cancelAndFinishNow()
        }
        return try await said.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// A recording's settings: speech quality, mono for the microphone.
    fileprivate static func settings(_ format: RecordingFormat, rate: Double, channels: Int) -> [String: Any] {
        switch format {
        case .wav: [AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: rate, AVNumberOfChannelsKey: channels, AVLinearPCMBitDepthKey: 16,
                    AVLinearPCMIsFloatKey: false, AVLinearPCMIsBigEndianKey: false]
        case .m4a: [AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: rate, AVNumberOfChannelsKey: channels, AVEncoderBitRateKey: 64000 * channels]
        }
    }

    // MARK: Speaking and showing

    @MainActor static func speak(_ what: Saying) async throws {
        switch what {
        case .words(let words): await Voice.shared.say(words)
        case .recording(let data, _):
            let player = try AVAudioPlayer(data: data)
            guard player.play() else { throw failed("this Mac could not play that recording") }
            while player.isPlaying { try await Task.sleep(for: .milliseconds(100)) }
        }
    }

    @MainActor static func show(_ what: Showing) throws { try Shown.shared.show(what) }
}

/// One photo from a camera, once it has had a moment to set its exposure.
private final class Photo: NSObject, AVCapturePhotoCaptureDelegate, @unchecked Sendable {
    private var taken: CheckedContinuation<CGImage, any Error>?

    static func take(with camera: AVCaptureDevice) async throws -> CGImage {
        let session = AVCaptureSession()
        let output = AVCapturePhotoOutput()
        guard let input = try? AVCaptureDeviceInput(device: camera), session.canAddInput(input), session.canAddOutput(output) else {
            throw failed("Waypoint may not use the camera; allow it in System Settings, Privacy & Security, Camera")
        }
        session.addInput(input)
        session.addOutput(output)
        session.startRunning()
        defer { session.stopRunning() }
        // A camera just started sees dark until it has set its exposure: a moment at least, then until it is done, up to a few seconds.
        let started = ContinuousClock.now
        repeat { try await Task.sleep(for: .milliseconds(100)) } while
            ContinuousClock.now - started < .milliseconds(700) || (camera.isAdjustingExposure || camera.isAdjustingWhiteBalance) && ContinuousClock.now - started < .seconds(3)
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

/// The microphone, recorded.
private enum Microphone {
    static func record(to file: URL, seconds: Double, format: RecordingFormat) async throws {
        guard await AVCaptureDevice.requestAccess(for: .audio) else {
            throw failed("Waypoint may not use the microphone; allow it in System Settings, Privacy & Security, Microphone")
        }
        let recorder = try AVAudioRecorder(url: file, settings: MacHardware.settings(format, rate: 16000, channels: 1))
        guard recorder.record(forDuration: seconds) else { throw failed("the microphone could not be recorded") }
        try await Task.sleep(for: .seconds(seconds))
        while recorder.isRecording { try await Task.sleep(for: .milliseconds(50)) }
    }
}

/// What apps or the whole Mac play, recorded by ScreenCaptureKit.
private final class Sound: NSObject, SCStreamOutput, @unchecked Sendable {
    private let lock = NSLock()
    private var file: AVAudioFile?
    private var problem: (any Error)?
    private let url: URL, format: RecordingFormat

    private init(url: URL, format: RecordingFormat) { (self.url, self.format) = (url, format) }

    static func record(_ filter: SCContentFilter, to url: URL, seconds: Double, format: RecordingFormat) async throws {
        let configuration = SCStreamConfiguration()
        configuration.capturesAudio = true
        configuration.excludesCurrentProcessAudio = true
        configuration.sampleRate = 48000
        configuration.channelCount = 2
        // The picture is not wanted: as little of it as there can be.
        (configuration.width, configuration.height) = (2, 2)
        configuration.minimumFrameInterval = CMTime(value: 1, timescale: 1)
        let sound = Sound(url: url, format: format)
        let stream = SCStream(filter: filter, configuration: configuration, delegate: nil)
        try stream.addStreamOutput(sound, type: .audio, sampleHandlerQueue: .global(qos: .userInitiated))
        try await stream.startCapture()
        try? await Task.sleep(for: .seconds(seconds))
        try? await stream.stopCapture()
        try sound.lock.withLock {
            if let problem = sound.problem { throw problem }
            guard sound.file != nil else { throw failed("nothing was playing") }
            sound.file = nil // closes it
        }
    }

    func stream(_: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .audio, let description = sample.formatDescription?.audioStreamBasicDescription,
              let format = AVAudioFormat(standardFormatWithSampleRate: description.mSampleRate, channels: description.mChannelsPerFrame) else { return }
        lock.withLock {
            guard problem == nil else { return }
            do {
                let frames = AVAudioFrameCount(sample.numSamples)
                guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames) else { return }
                buffer.frameLength = frames
                try sample.copyPCMData(fromRange: 0..<sample.numSamples, into: buffer.mutableAudioBufferList)
                if file == nil {
                    file = try AVAudioFile(forWriting: url, settings: MacHardware.settings(self.format, rate: format.sampleRate, channels: Int(format.channelCount)),
                                           commonFormat: .pcmFormatFloat32, interleaved: false)
                }
                try file?.write(from: buffer)
            } catch { problem = error }
        }
    }
}

/// This Mac's own voice.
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

/// What an agent shows the person: a panel above the other windows, until they close it or the next comes.
@MainActor private final class Shown {
    static let shared = Shown()
    private var panel: NSPanel?

    func show(_ what: Showing) throws {
        let view: NSView
        switch what {
        case .words(let words):
            let text = NSTextField(wrappingLabelWithString: words)
            text.font = .systemFont(ofSize: 18)
            text.preferredMaxLayoutWidth = 480
            view = text
        case .image(let data, _):
            guard let image = NSImage(data: data) else { throw failed("that is not an image this Mac can show") }
            let fit = min(1, 640 / max(image.size.width, image.size.height))
            image.size = NSSize(width: image.size.width * fit, height: image.size.height * fit)
            view = NSImageView(image: image)
        }
        panel?.close()
        let panel = NSPanel(contentRect: .zero, styleMask: [.titled, .closable, .utilityWindow, .nonactivatingPanel], backing: .buffered, defer: false)
        panel.title = "Waypoint"
        panel.level = .floating
        panel.isReleasedWhenClosed = false
        let padded = NSStackView(views: [view])
        padded.edgeInsets = NSEdgeInsets(top: 16, left: 16, bottom: 16, right: 16)
        panel.contentView = padded
        panel.setContentSize(padded.fittingSize)
        panel.center()
        panel.orderFrontRegardless()
        self.panel = panel
    }
}
