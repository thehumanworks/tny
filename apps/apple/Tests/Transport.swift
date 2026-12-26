#if os(macOS)
    import Foundation

    /// Exercise the actual pipes with an offline stand-in for tny. No provider,
    /// workspace contents or user configuration are needed.
    @MainActor
    func checkTransport() async throws {
        let files = FileManager.default
        let dir = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try files.createDirectory(at: dir, withIntermediateDirectories: false)
        defer { try? files.removeItem(at: dir) }
        let executable = dir.appendingPathComponent("fake tny")
        let agent = LocalAgent(executable: executable, workspace: dir)
        func install(_ script: String) throws {
            try ("#!/bin/sh\nset -eu\n" + script).write(to: executable, atomically: true, encoding: .utf8)
            try files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: executable.path)
        }
        try install(
            #"""
            test "$#" -eq 4 && test "$*" = "ask --ui --resume abc" || exit 2
            wait_for_preview() {
                i=0
                while [ ! -f "$1" ]; do
                    i=$((i+1))
                    [ "$i" -lt 100 ] || exit 3
                    /bin/sleep 0.05
                done
            }
            /bin/cat > prompt
            printf '{"type":"delta","text":"caf\303'
            /bin/sleep 0.05
            printf '\251"}\n'
            wait_for_preview first
            printf '%s\n' '{"type":"reset"}' '{"type":"delta","text":"again"}'
            wait_for_preview second
            printf '%s\n' '{"type":"done","output":"final","session_id":"abc","error":null}'
            """#)
        let prompt = "/quit\n" + String(repeating: "🍎", count: 50_000) + "\n"
        var previews: [String] = []
        let reply = try await agent.run(prompt: prompt, resume: "abc") { text in
            previews.append(text)
            if text == "café" || text == "again" {
                let ack = dir.appendingPathComponent(text == "café" ? "first" : "second")
                _ = files.createFile(atPath: ack.path, contents: nil)
            }
        }
        let sent = try Data(contentsOf: dir.appendingPathComponent("prompt"))
        precondition(sent == Data(prompt.utf8))
        precondition(reply.output == "final" && reply.session == "abc")
        precondition(previews.contains("café") && previews.contains("again"))

        let done = #"echo '{"type":"done","session_id":null,"output":"ok","error":null}'"#
        try install("/bin/cat >/dev/null\n" + done)
        let ephemeral = try await agent.run(prompt: "test", resume: nil) { _ in }
        precondition(ephemeral.session == nil && ephemeral.output == "ok")
        do {
            _ = try await agent.run(prompt: "test", resume: "abc") { _ in }
            preconditionFailure("A resumed turn lost its session")
        } catch {}

        for script in [
            done + "\nexit 1", done + "\n" + done, "echo malformed", "exit 0",
            #"echo '{"type":"done","output":"","error":"private-text"}'"#,
            #"echo '{"type":"done","output":"incomplete","session_id":null}'"#,
            #"echo '{"type":"done","output":"incomplete","error":null}'"#,
            #"printf '{"type":"delta","text":"%1048577s"}\n' x"#,
        ] {
            try install("/bin/cat >/dev/null\necho private-text >&2\n" + script)
            do {
                _ = try await agent.run(prompt: "test", resume: nil) { _ in }
                preconditionFailure("Accepted failed or malformed CLI turn")
            } catch {
                precondition(!error.localizedDescription.contains("private-text"))
                if script.contains("1048577") { precondition(error.localizedDescription.contains("1 MiB")) }
            }
        }

        // A stalled writer must not keep a session lock after cancellation.
        try install("trap '' INT TERM\necho $$ > pid\nexec /bin/sleep 10")
        let task = Task { try await agent.run(prompt: prompt, resume: nil) { _ in } }
        let pidFile = dir.appendingPathComponent("pid")
        for _ in 0..<100 {
            if files.fileExists(atPath: pidFile.path) { break }
            try await Task.sleep(for: .milliseconds(25))
        }
        let raw = try String(contentsOf: pidFile, encoding: .utf8)
        guard let pid = Int32(raw.trimmingCharacters(in: .newlines)), pid > 1 else {
            preconditionFailure("Missing process ID")
        }
        task.cancel()
        do {
            _ = try await task.value
            preconditionFailure("Cancelled turn completed")
        } catch is CancellationError {}
        precondition(kill(pid, 0) == -1 && errno == ESRCH)
    }
#endif
