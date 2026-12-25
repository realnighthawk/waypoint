extension Call {
    /// The call in words, for a person: “claude.ai checked where this phone is.”
    var sentence: String {
        let what = detail ?? "\(connection), \(tool)"
        let did = switch tool.prefix(while: { $0 != "_" }) {
        case _ where connection == "actions": (ran: "prepared", tried: "prepare")
        case "create": (ran: "added", tried: "add")
        case "update": (ran: "changed", tried: "change")
        case "delete": (ran: "deleted", tried: "delete")
        case "set": (ran: "set", tried: "set")
        case "cancel": (ran: "cancelled", tried: "cancel")
        default: (ran: "checked", tried: "check")
        }
        return switch outcome {
        case .ran: "\(by) \(did.ran) \(what)."
        case .failed: "\(by) tried to \(did.tried) \(what), and it failed."
        case .denied: "\(by) was refused \(connection)."
        }
    }
}
