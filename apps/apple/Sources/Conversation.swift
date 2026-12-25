import Combine
import Foundation

struct Turn: Identifiable {
    let id = UUID()
    let prompt: String?
    let reply: Reply
}

@MainActor final class Conversation: ObservableObject {
    @Published private(set) var turns: [Turn] = []
    @Published private(set) var preview: Reply?
    @Published private(set) var running: Task<Void, Never>?
    @Published var problem: String?
    var following = true
    @Published var importing = false
    @Published var source = ""
    @Published var pasting = false
    @Published private var composed = ""
    private var prefix = ""
    private var fragments: [(origin: String, text: String)] = []
    var draft: String {
        get { composed }
        set {
            // Manual edits transfer ownership of all existing text to the user.
            fragments.removeAll()
            prefix = newValue
            composed = newValue
        }
    }
    private var session: String?
    #if os(macOS)
        @Published private(set) var agent: LocalAgent?
        @Published var disconnecting = false
    #endif

    init() { show(Self.example) }

    func stage(_ text: String, from origin: String) {
        if let index = fragments.firstIndex(where: { $0.origin == origin }) {
            fragments[index].text = text
        } else {
            fragments.append((origin, text))
        }
        composed = ([prefix] + fragments.map(\.text)).filter { !$0.isEmpty }.joined(separator: "\n")
    }

    func show(_ text: String) {
        guard running == nil else { return }
        #if os(macOS)
            guard agent == nil else { return }
        #endif
        do {
            guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw ClientError("Paste a Tiny reply or a tny-md document.")
            }
            let plain = text.replacingOccurrences(of: "\r\n", with: "\n")
            let standalone = plain.hasPrefix("---\ntny: 1\n---")
            let reply = try Reply(text, standalone: standalone)
            reset()
            turns = [Turn(prompt: nil, reply: reply)]
            source = ""
            pasting = false
        } catch { problem = error.localizedDescription }
    }

    func open(_ url: URL) throws {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        guard try url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true else {
            throw ClientError("Choose a text file.")
        }
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        guard let data = try file.read(upToCount: (1 << 20) + 1),
            data.count <= 1 << 20, let text = String(data: data, encoding: .utf8)
        else {
            throw ClientError("Choose a UTF-8 reply up to 1 MiB.")
        }
        show(text)
    }

    func reset() {
        guard running == nil else { return }
        turns.last?.reply.retire()
        turns = []
        session = nil
        problem = nil
        draft = composed
        #if os(macOS)
            agent = nil
        #endif
    }

    #if os(macOS)
        func connect(_ local: LocalAgent) {
            guard running == nil else { return }
            reset()
            agent = local
        }

        func send() {
            guard let agent, running == nil, !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            else { return }
            let prompt = draft
            problem = nil
            turns.last?.reply.retire()
            running = Task {
                defer {
                    preview = nil
                    running = nil
                }
                do {
                    let result = try await agent.run(prompt: prompt, resume: session) { text in
                        self.preview = try? Reply(text, complete: false)
                    }
                    try Task.checkCancellation()
                    session = result.session
                    let reply = try Reply(result.output)
                    turns.append(Turn(prompt: prompt, reply: reply))
                    draft = ""
                    if session == nil {
                        problem = "This turn was not saved. Your next message starts a new session."
                    }
                } catch is CancellationError {
                    problem = "Stopped. Your prompt is still in the editor."
                } catch {
                    problem = error.localizedDescription
                }
            }
        }
    #endif

    static let example = #"""
        ~~~tny-ui
        {"id":"build","title":"Release checks","badge":"Sample","accent":"mint","metrics":[["Passing","41 / 42"],["Duration","2m 18s"],["Retries",1]],"progress":98,"steps":[["Compile","done"],["Test","blocked"],["Package","pending"]],"text":"One timing test failed. Choose how to rerun it below."}
        ~~~
        ~~~tny-md
        ---
        tny: 1
        ---
        <form id="retry">
          <choice id="scope" label="Run" value="failed">
            <option value="failed">Failed tests</option>
            <option value="all">Entire suite</option>
          </choice>
          <slider id="workers" label="Parallel workers" min="1" max="8" value="3" />
          <check id="logs">Include debug logs</check>
          <when for="logs"><text tone="muted">Check the logs for sensitive data before sharing.</text></when>
          <row>
            <button action="submit">Prepare draft</button>
            <button action="reset" variant="secondary">Reset</button>
          </row>
        </form>
        ~~~
        """#
}
