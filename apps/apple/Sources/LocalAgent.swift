#if os(macOS)
    import Darwin
    import Foundation

    /// One CLI invocation per turn. The process alone owns the saved session.
    struct LocalAgent: Sendable {
        let executable: URL
        let workspace: URL

        private enum Failure: LocalizedError {
            case pipe, protocolError, tooLarge, longPrompt, failed

            var errorDescription: String? {
                switch self {
                case .pipe: "Could not exchange data with Tiny."
                case .protocolError: "Invalid reply. Check that this Tiny build supports ask --ui."
                case .tooLarge: "Tiny's reply exceeds the 1 MiB limit."
                case .longPrompt: "Keep your message within 4 MiB."
                case .failed: "Tiny could not complete the turn. Check tny status in the workspace."
                }
            }
        }

        private enum Event: Decodable {
            case delta(String)
            case reset
            case done(String, String?)

            private enum Key: String, CodingKey { case type, text, session_id, output, error }

            init(from decoder: Decoder) throws {
                let fields = try decoder.container(keyedBy: Key.self)
                switch try fields.decode(String.self, forKey: .type) {
                case "reset": self = .reset
                case "delta": self = try .delta(fields.decode(String.self, forKey: .text))
                case "done":
                    // The final error and session keys must be present even when null.
                    guard try fields.decodeNil(forKey: .error) else { throw Failure.failed }
                    self = try .done(
                        fields.decode(String.self, forKey: .output),
                        fields.decode(String?.self, forKey: .session_id)
                    )
                default: throw Failure.protocolError
                }
            }
        }

        private struct Stream {
            static let limit = 1 << 20
            var line = Data()
            var preview = ""
            var result: (output: String, session: String?)?

            // Frame bytes before decoding so a split UTF-8 scalar is never lost.
            mutating func append(_ bytes: ArraySlice<UInt8>) throws {
                var start = bytes.startIndex
                for end in bytes.indices where bytes[end] == 10 {
                    line.append(contentsOf: bytes[start..<end])
                    guard result == nil else { throw Failure.protocolError }
                    let event: Event
                    do { event = try JSONDecoder().decode(Event.self, from: line) } catch is DecodingError {
                        throw Failure.protocolError
                    }
                    switch event {
                    case .delta(let text):
                        preview.append(text)
                        guard preview.utf8.count <= Self.limit else { throw Failure.tooLarge }
                    case .reset:
                        preview = ""
                    case .done(let text, let session):
                        guard text.utf8.count <= Self.limit else { throw Failure.tooLarge }
                        result = (text, session)
                    }
                    line.removeAll(keepingCapacity: true)
                    start = end + 1
                }
                line.append(contentsOf: bytes[start...])
                // A JSON escape can use six bytes per byte of decoded text.
                guard line.count <= 6 * Self.limit + 4096 else { throw Failure.tooLarge }
            }
        }

        func run(
            prompt: String, resume: String?,
            onUpdate: @escaping @MainActor @Sendable (String) -> Void
        ) async throws -> (output: String, session: String?) {
            try Task.checkCancellation()
            guard prompt.utf8.count <= 4 << 20 else { throw Failure.longPrompt }
            let process = Process()
            process.executableURL = executable
            process.currentDirectoryURL = workspace
            var arguments = ["ask", "--ui"]
            if let resume {
                guard !resume.isEmpty, !resume.hasPrefix("-"), resume != "last",
                    !resume.utf8.contains(0)
                else { throw Failure.protocolError }
                arguments += ["--resume", resume]
            }
            process.arguments = arguments
            let input = Pipe()
            let output = Pipe()
            process.standardInput = input
            process.standardOutput = output
            // stderr may contain private provider details. Never include it in a reply.
            process.standardError = FileHandle.nullDevice

            // Drain stdout even while a large prompt is in flight. Neither a full
            // pipe nor a silent process should block the cooperative thread pool.
            let writer = input.fileHandleForWriting
            let reader = output.fileHandleForReading
            let w = writer.fileDescriptor
            let r = reader.fileDescriptor
            guard fcntl(w, F_SETNOSIGPIPE, 1) == 0,
                fcntl(w, F_SETFL, O_NONBLOCK) == 0,
                fcntl(r, F_SETFL, O_NONBLOCK) == 0
            else { throw Failure.pipe }
            try process.run()
            defer {
                try? writer.close()
                try? reader.close()
            }
            do {
                let reply = try await exchange(process, writer, reader, Data(prompt.utf8), onUpdate)
                guard resume == nil || reply.session == resume else { throw Failure.protocolError }
                return reply
            } catch {
                // Allow Tiny to close its journal as on Ctrl-C. Wait for this
                // writer to exit before letting another turn resume the session.
                await Task.detached {
                    guard process.isRunning else { return }
                    process.interrupt()
                    for _ in 0..<40 {
                        if !process.isRunning { return }
                        try? await Task.sleep(for: .milliseconds(25))
                    }
                    if process.isRunning { kill(process.processIdentifier, SIGKILL) }
                    process.waitUntilExit()
                }.value
                throw error
            }
        }

        private func exchange(
            _ process: Process, _ writer: FileHandle, _ reader: FileHandle, _ data: Data,
            _ onUpdate: @escaping @MainActor @Sendable (String) -> Void
        ) async throws -> (output: String, session: String?) {
            let w = writer.fileDescriptor
            let r = reader.fileDescriptor
            var offset = 0
            var sent = false
            var eof = false
            var dirty = false
            var buffer = [UInt8](repeating: 0, count: 32_768)
            var stream = Stream()
            var nextUpdate = ContinuousClock.now
            while !eof || process.isRunning {
                try Task.checkCancellation()
                if offset < data.count {
                    let n = data.withUnsafeBytes {
                        write(w, $0.baseAddress?.advanced(by: offset), data.count - offset)
                    }
                    if n > 0 { offset += n } else if errno != EAGAIN && errno != EINTR { throw Failure.pipe }
                }
                if !sent, offset == data.count {
                    try writer.close()
                    sent = true
                }
                let n = eof ? 0 : read(r, &buffer, buffer.count)
                if n > 0 {
                    try stream.append(buffer[..<n])
                    dirty = dirty || buffer[..<n].contains(10)
                } else if n == 0 {
                    eof = true
                } else if errno != EAGAIN && errno != EINTR {
                    throw Failure.pipe
                }
                if dirty, stream.result == nil, ContinuousClock.now >= nextUpdate {
                    await onUpdate(stream.preview)
                    nextUpdate = .now + .milliseconds(100)
                    dirty = false
                }
                if n <= 0 { try await Task.sleep(for: .milliseconds(15)) }
            }
            try Task.checkCancellation()
            guard process.terminationReason == .exit, process.terminationStatus == 0 else {
                throw Failure.failed
            }
            guard sent, stream.line.isEmpty, let result = stream.result else { throw Failure.protocolError }
            return result
        }
    }
#endif
