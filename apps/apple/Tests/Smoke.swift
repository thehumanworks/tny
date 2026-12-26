import SwiftUI

@main struct Smoke {
    @MainActor static func main() async throws {
        try await checkTransport()
        let chat = Conversation()
        guard let sample = chat.turns.first?.reply, sample.blocks.count == 2,
            case .card(let card) = sample.blocks[0], card.progress == 98,
            case .form(let form) = sample.blocks[1], form.live
        else {
            fatalError("Invalid sample")
        }
        // Exercise native layout at a phone width and a desktop width.
        for width in [320.0, 640.0] {
            let view = ReplyView(reply: sample, stage: chat.stage).frame(width: width)
            let host = NSHostingView(rootView: view)
            let size = host.fittingSize
            precondition(size.width == width && size.height > 100)
        }
        let source = #"""
            ~~~tny-ui
            {"id":"x","choices":[["Plan","Make a plan"]],"bars":[["A",1.2]],"steps":[["Tests","done"]]}
            ~~~
            """#
        let reply = try Reply(source)
        guard case .card(let action) = reply.blocks[0] else { fatalError("Missing card") }
        let pick = GestureRequest(op: "card", card: "x", id: action.choices[0].id, value: .empty)
        let preview = try Reply(source, complete: false)
        do {
            _ = try preview.interact(pick)
            fatalError("Preview accepted input")
        } catch is ClientError {}
        let selection = try reply.interact(pick)
        precondition(selection?.contains("Make a plan") == true)

        chat.draft = "My note"
        chat.stage("One", from: "cards")
        chat.stage("Form", from: "form-1")
        chat.stage("Two", from: "cards")
        precondition(chat.draft == "My note\nTwo\nForm")
        chat.draft = "Hand edit"
        chat.stage("Next", from: "cards")
        precondition(chat.draft == "Hand edit\nNext")
        chat.show("---\ntny: 1\n---\n<button action=\"submit\">OK</button>")
        guard case .form = chat.turns[0].reply.blocks[0] else { fatalError("Standalone form") }
        precondition(!sample.active)

        let executable = URL(fileURLWithPath: CommandLine.arguments[1])
        let bundle = Bundle(
            url: executable.deletingLastPathComponent().deletingLastPathComponent()
                .deletingLastPathComponent())
        precondition(bundle?.url(forAuxiliaryExecutable: "tny")?.path == executable.path)
        let workspace = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
        chat.connect(LocalAgent(executable: executable, workspace: workspace))
        chat.draft = "What should I do?"
        chat.send()
        await chat.running?.value
        guard let live = chat.turns.first?.reply else { fatalError(chat.problem ?? "Missing reply") }
        _ = try live.interact(GestureRequest(op: "set", form: 0, id: "name", value: .text("Café")))
        let draft = try live.interact(GestureRequest(op: "press", form: 0, id: "submit"))
        precondition(draft == "Name = Café" && chat.running == nil)
        chat.stage(draft!, from: "form-0")
        chat.send()
        await chat.running?.value
        guard chat.turns.count == 2, case .prose("agreed") = chat.turns[1].reply.blocks.first else {
            fatalError(chat.problem ?? "Failed resume")
        }
        precondition(!live.active && chat.draft.isEmpty)
        print("Native controls, transport, staging and two Tiny turns passed")
    }
}
