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

    static var speechToWords: Bool { AppleMedia.speechToWords }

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
            return try AppleMedia.jpeg(try await AppleMedia.photo(with: camera), largest: largest)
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
            return try AppleMedia.jpeg(image, largest: largest)
        default: throw failed("this Mac does not see from that")
        }
    }

    private static func shareable() async throws -> SCShareableContent {
        do { return try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true) } catch {
            throw failed("Waypoint may not record this Mac's screen; allow it in System Settings, Privacy & Security, Screen & System Audio Recording")
        }
    }

    // MARK: Hearing

    static func hear(_ source: Endpoint, app: InterfaceApp?, seconds: Double, recording: RecordingFormat?, words: Bool) async throws -> Heard {
        let file = FileManager.default.temporaryDirectory.appending(path: "waypoint-\(UUID().uuidString).\(recording == .m4a ? "m4a" : "wav")")
        defer { try? FileManager.default.removeItem(at: file) }
        // Words are made from a recording too; then the recording is given only if it was asked for.
        let format = recording ?? .wav
        switch source.kind {
        case .microphone: try await AppleMedia.record(to: file, seconds: seconds, format: format)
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
        let said = words ? try await AppleMedia.transcribe(file) : nil
        return Heard(recording: recording == nil ? nil : try Data(contentsOf: file), words: said)
    }

    /// Listens until nobody follows, saying the words of each phrase as it ends: to the microphone, or to what an app or the whole Mac plays.
    static func listen(_ source: Endpoint, app: InterfaceApp?, phrases: Changes) {
        guard source.kind != .microphone else { return AppleMedia.listenToMicrophone(phrases) }
        Task {
            do {
                let content = try await shareable()
                guard let display = content.displays.first(where: { $0.displayID == CGMainDisplayID() }) ?? content.displays.first else { throw failed("this Mac shows no display") }
                let filter: SCContentFilter
                if source.kind == .appSound {
                    guard let app, let playing = content.applications.first(where: { $0.bundleIdentifier == app.id }) else { throw failed("\(app?.name ?? "that app") is not open") }
                    filter = SCContentFilter(display: display, including: [playing], exceptingWindows: [])
                } else {
                    filter = SCContentFilter(display: display, excludingApplications: [], exceptingWindows: [])
                }
                let feeding = Feeding()
                let stream = SCStream(filter: filter, configuration: Sound.configuration(), delegate: nil)
                // ScreenCaptureKit holds its outputs weakly: the feeding lives as long as the stream, until the listening stops.
                let held = Held((stream, feeding))
                let listening = try await Listening.start(phrases) { Task { try? await held.value.0.stopCapture() } }
                feeding.listening = listening
                try stream.addStreamOutput(feeding, type: .audio, sampleHandlerQueue: .global(qos: .userInitiated))
                try await stream.startCapture()
            } catch {
                _ = phrases.failed(reason: (error as? CapabilityError)?.localizedDescription ?? error.localizedDescription)
            }
        }
    }

    // MARK: Speaking and showing

    @MainActor static func speak(_ what: Saying) async throws { try await AppleMedia.speak(what) }

    @MainActor static func show(_ what: Showing) throws { try Shown.shared.show(what) }
}

/// What apps or the whole Mac play, recorded by ScreenCaptureKit.
private final class Sound: NSObject, SCStreamOutput, @unchecked Sendable {
    private let lock = NSLock()
    private var file: AVAudioFile?
    private var problem: (any Error)?
    private let url: URL, format: RecordingFormat

    private init(url: URL, format: RecordingFormat) { (self.url, self.format) = (url, format) }

    /// Sound only: the picture is not wanted, so as little of it as there can be.
    static func configuration() -> SCStreamConfiguration {
        let configuration = SCStreamConfiguration()
        configuration.capturesAudio = true
        configuration.excludesCurrentProcessAudio = true
        configuration.sampleRate = 48000
        configuration.channelCount = 2
        (configuration.width, configuration.height) = (2, 2)
        configuration.minimumFrameInterval = CMTime(value: 1, timescale: 1)
        return configuration
    }

    static func record(_ filter: SCContentFilter, to url: URL, seconds: Double, format: RecordingFormat) async throws {
        let sound = Sound(url: url, format: format)
        let stream = SCStream(filter: filter, configuration: configuration(), delegate: nil)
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
        guard type == .audio else { return }
        lock.withLock {
            guard problem == nil else { return }
            do {
                guard let buffer = try Self.buffer(of: sample) else { return }
                let format = buffer.format
                if file == nil {
                    file = try AVAudioFile(forWriting: url, settings: AppleMedia.settings(self.format, rate: format.sampleRate, channels: Int(format.channelCount)),
                                           commonFormat: .pcmFormatFloat32, interleaved: false)
                }
                try file?.write(from: buffer)
            } catch { problem = error }
        }
    }

    /// What ScreenCaptureKit heard, as a buffer of samples.
    static func buffer(of sample: CMSampleBuffer) throws -> AVAudioPCMBuffer? {
        guard let description = sample.formatDescription?.audioStreamBasicDescription,
              let format = AVAudioFormat(standardFormatWithSampleRate: description.mSampleRate, channels: description.mChannelsPerFrame) else { return nil }
        let frames = AVAudioFrameCount(sample.numSamples)
        guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames) else { return nil }
        buffer.frameLength = frames
        try sample.copyPCMData(fromRange: 0..<sample.numSamples, into: buffer.mutableAudioBufferList)
        return buffer
    }
}

/// What apps or the whole Mac play, given to a listening as it comes.
private final class Feeding: NSObject, SCStreamOutput, @unchecked Sendable {
    var listening: Listening?

    func stream(_: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .audio, let buffer = try? Sound.buffer(of: sample) else { return }
        listening?.feed(buffer)
    }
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
