extension Call {
    /// The call in words, for a person: “claude.ai checked where this phone is”.
    var sentence: String {
        let what = detail ?? "\(connection), \(tool)"
        return switch outcome {
        case .ran: "\(by) checked \(what)."
        case .failed: "\(by) tried to check \(what), and it failed."
        case .denied: "\(by) was refused \(connection)."
        }
    }
}
