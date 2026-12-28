import AVFoundation
import Foundation

/// This iPhone's cameras, microphone, speaker and screen, as the interface drives them (ADR 0015). iOS gives them to Waypoint only while it
/// is open: a call that comes with the phone locked is answered by its notification extension, which may use none of them. So each is said
/// to work only while Waypoint is open, in the app and in the extension alike, and the app keeps what the person allowed for the
/// extensions to say the same. No other app's screen, controls or sound is any app's on an iPhone, nor a cellular call's.
final class PhoneInterface: Permitted, InterfaceAdapter, @unchecked Sendable {
    let name = "interface", title = "Interface", symbol = "camera.on.rectangle"
    let summary = "See, hear, speak and show with this phone, while Waypoint is open."
    let privacyPane: String? = nil

    /// Whether Waypoint is open on the screen now: the app says, as it alone can know. In an extension, never.
    nonisolated(unsafe) static var onScreen: @Sendable () async -> Bool = { false }
    /// Shows words or an image in the app, which says how.
    nonisolated(unsafe) static var showing: @Sendable (Showing) async -> Void = { _ in }

    private static let usableKey = "interface-usable"

    /// The camera or the microphone, as the app last saw them allowed.
    var allowed: Bool { !Self.usable.isEmpty }

    func ask() async -> Bool {
        _ = await AVCaptureDevice.requestAccess(for: .video)
        _ = await AVCaptureDevice.requestAccess(for: .audio)
        Self.see()
        return allowed
    }

    /// What may be used, as the app sees it now, kept for the extensions; in an extension, as the app last saw it.
    private static var usable: Set<String> {
        if Station.isExtension { return Set(Station.choices.stringArray(forKey: usableKey) ?? []) }
        return see()
    }

    @discardableResult private static func see() -> Set<String> {
        let refused: [AVAuthorizationStatus] = [.denied, .restricted]
        var usable: Set<String> = []
        if !refused.contains(AVCaptureDevice.authorizationStatus(for: .video)) { usable.insert("camera") }
        if !refused.contains(AVCaptureDevice.authorizationStatus(for: .audio)) { usable.insert("microphone") }
        if !Station.isExtension { Station.choices.set(Array(usable).sorted(), forKey: usableKey) }
        return usable
    }

    func hardware() -> Hardware {
        let open = { (kind: EndpointKind, name: String?) in Endpoint(kind: kind, name: name, onlyWhileOpen: true) }
        let usable = Self.usable
        let cameras = usable.contains("camera") ? [open(.camera, "back"), open(.camera, "front")] : []
        let microphone = usable.contains("microphone") ? [open(.microphone, nil)] : []
        return Hardware(sees: cameras, hears: microphone, speaks: [open(.speaker, nil)], shows: [open(.display, nil)],
                        speechToWords: AppleMedia.speechToWords, wordsToSpeech: true, formats: [.wav, .m4a], controls: false, apps: [])
    }

    func see(source: Endpoint, app: InterfaceApp?, largest: UInt32) async throws -> Data {
        try await whileOpen("its camera")
        let position: AVCaptureDevice.Position = source.name == "front" ? .front : .back
        guard let camera = AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: position) else { throw failed("this iPhone has no \(source.name ?? "") camera") }
        return try await answering { try AppleMedia.jpeg(try await AppleMedia.photo(with: camera), largest: largest) }
    }

    func hear(source: Endpoint, app: InterfaceApp?, seconds: Double, recording: RecordingFormat?, words: Bool) async throws -> Heard {
        try await whileOpen("its microphone")
        let format = recording ?? .wav
        let file = FileManager.default.temporaryDirectory.appending(path: "waypoint-\(UUID().uuidString).\(format == .m4a ? "m4a" : "wav")")
        defer { try? FileManager.default.removeItem(at: file) }
        return try await answering {
            try await AppleMedia.record(to: file, seconds: seconds, format: format)
            let said = words ? try await AppleMedia.transcribe(file) : nil
            return Heard(recording: recording == nil ? nil : try Data(contentsOf: file), words: said)
        }
    }

    func speak(sink: Endpoint, what: Saying) async throws {
        try await whileOpen("its speaker")
        try await answering { try await AppleMedia.speak(what) }
    }

    func show(sink: Endpoint, what: Showing) async throws {
        try await whileOpen("its screen")
        await Self.showing(what)
    }

    /// The microphone, followed: begun while Waypoint is open, it goes on with the phone locked, as an app recording may.
    func listen(source: Endpoint, app: InterfaceApp?, phrases: Changes) throws {
        Task {
            guard await Self.onScreen() else {
                _ = phrases.failed(reason: "this iPhone lets Waypoint begin listening only while Waypoint is open on its screen; ask the person to open it")
                return
            }
            AppleMedia.listenToMicrophone(phrases)
        }
    }

    /// Nothing of an app's on an iPhone.
    func read(app: InterfaceApp, menu: String?, find: String?) async throws -> AppControls { throw failed("an iPhone lets no app use another's controls") }
    func press(control: String) async throws -> AppControls { throw failed("an iPhone lets no app use another's controls") }
    func typeInto(control: String, text: String, replace: Bool, enter: Bool) async throws -> AppControls { throw failed("an iPhone lets no app use another's controls") }
    func control(id: String) -> String? { nil }

    private func whileOpen(_ what: String) async throws {
        guard await Self.onScreen() else { throw failed("this iPhone lets Waypoint use \(what) only while Waypoint is open on its screen; ask the person to open it") }
    }

    private func answering<T>(_ work: () async throws -> T) async throws -> T {
        do { return try await work() } catch let error as CapabilityError { throw error } catch { throw failed(error.localizedDescription) }
    }
}
