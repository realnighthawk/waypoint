extension Call {
    /// The call in words, for a person: “claude.ai checked where this phone is.”
    var sentence: String {
        let what = detail ?? "\(connection), \(tool)"
        let did = connection == "actions" ? (ran: "prepared", tried: "prepare") : (ran: "checked", tried: "check")
        return switch outcome {
        case .ran: "\(by) \(did.ran) \(what)."
        case .failed: "\(by) tried to \(did.tried) \(what), and it failed."
        case .denied: "\(by) was refused \(connection)."
        }
    }
}
