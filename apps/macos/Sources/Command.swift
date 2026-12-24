import Foundation

/// One of macOS's own commands, run for a capability.
enum Command {
    /// Runs it and gives what it printed. One that takes too long (it may be waiting for the person) is stopped.
    static func output(of command: String, _ arguments: [String], within limit: Duration) async throws -> String {
        let process = Process(), out = Pipe(), problems = Pipe()
        process.executableURL = URL(filePath: command)
        (process.arguments, process.standardOutput, process.standardError, process.standardInput) = (arguments, out, problems, FileHandle.nullDevice)
        let timer = Task {
            try await Task.sleep(for: limit)
            process.terminate()
        }
        defer { timer.cancel() }
        // Told of its end by a handler set before it starts: `waitUntilExit` can miss the end when called off the main thread, and wait forever.
        let (ended, end) = AsyncStream<Void>.makeStream()
        process.terminationHandler = { _ in end.finish() }
        try process.run()
        // Read on threads of their own, both at once, so neither pipe fills and stalls the command. The person's stop ends it too.
        let (output, error) = await withTaskCancellationHandler {
            async let printed = read(out), said = read(problems)
            let both = await (printed, said)
            for await _ in ended {}
            return both
        } onCancel: { process.terminate() }
        // Stopped by the person: it may still be on its way out, and has no status to read.
        try Task.checkCancellation()
        if process.terminationReason == .uncaughtSignal { throw failed("it was stopped after \(limit.components.seconds) seconds") }
        guard process.terminationStatus == 0 else { throw failed(error.isEmpty ? "it failed" : error) }
        return output
    }

    private static func read(_ pipe: Pipe) async -> String {
        let handle = pipe.fileHandleForReading
        return await withCheckedContinuation { done in
            DispatchQueue.global().async {
                done.resume(returning: String(decoding: handle.readDataToEndOfFile(), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines))
            }
        }
    }
}
