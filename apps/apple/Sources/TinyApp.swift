import SwiftUI
import UniformTypeIdentifiers

@main
struct TinyApp: App {
    var body: some Scene {
        WindowGroup {
            ConversationView()
                .tint(.teal)
                #if os(macOS)
                    .frame(minWidth: 420, minHeight: 480)
                #endif
        }
        #if os(macOS)
            .defaultSize(width: 720, height: 780)
        #endif
    }
}

private struct ConversationView: View {
    @StateObject private var chat = Conversation()

    var body: some View {
        NavigationStack {
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 24) {
                        ForEach(chat.turns) { turn in
                            if let prompt = turn.prompt {
                                Text(verbatim: prompt).textSelection(.enabled)
                                    .padding(12).background(
                                        .quaternary, in: RoundedRectangle(cornerRadius: 15)
                                    )
                                    .frame(maxWidth: .infinity, alignment: .trailing)
                            }
                            ReplyView(reply: turn.reply, stage: chat.stage)
                                .id(turn.id)
                        }
                        if chat.running != nil {
                            ProgressView("Thinking…").controlSize(.small)
                            if let partial = chat.preview {
                                ReplyView(reply: partial, stage: chat.stage)
                            }
                        }
                        #if os(macOS)
                            if offline && chat.turns.isEmpty {
                                ContentUnavailableView(
                                    "Review a reply", systemImage: "doc.text",
                                    description: Text("Open a file, paste a reply or try the sample."))
                            } else if chat.agent != nil && chat.turns.isEmpty && chat.running == nil {
                                ContentUnavailableView(
                                    "Ask Tiny", systemImage: "text.bubble",
                                    description: Text(
                                        "Try asking for a comparison table or a review form. Commands are disabled."
                                    ))
                            }
                        #endif
                        Color.clear.frame(height: 1).id("end")
                            .onAppear { chat.following = true }
                            .onDisappear { chat.following = false }
                    }
                    .frame(maxWidth: 680).padding(20).frame(maxWidth: .infinity)
                }
                .onChange(of: chat.turns.last?.id) { _, id in
                    if let id { proxy.scrollTo(id, anchor: .top) }
                }
                .onChange(of: chat.preview?.id) { previous, next in
                    if next != nil && (previous == nil || chat.following) { proxy.scrollTo("end") }
                }
                .scrollDismissesKeyboard(.interactively)
            }
            .safeAreaInset(edge: .bottom, spacing: 0) { composer }
            .navigationTitle("Tiny")
            #if os(iOS)
                .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItemGroup(placement: .primaryAction) {
                    #if os(macOS)
                        if chat.agent == nil {
                            Button("Connect to Tiny", action: connect)
                        } else {
                            Button("Disconnect") { chat.disconnecting = true }
                                .disabled(chat.running != nil)
                                .confirmationDialog("Leave this session?", isPresented: $chat.disconnecting) {
                                    Button("Disconnect", role: .destructive) { chat.reset() }
                                } message: {
                                    Text(
                                        "This window will clear the conversation and keep your unsent draft.")
                                }
                        }
                    #endif
                    if offline {
                        Menu {
                            Button("Open file…", systemImage: "doc") { chat.importing = true }
                            Button("Paste reply…", systemImage: "doc.on.clipboard") { chat.pasting = true }
                            Button("Show sample", systemImage: "square.text.square") {
                                chat.show(Conversation.example)
                            }
                        } label: {
                            Label("Review offline", systemImage: "doc.badge.plus")
                        }
                    }
                }
            }
        }
        .onDisappear { chat.running?.cancel() }
        .fileImporter(isPresented: $chat.importing, allowedContentTypes: [.text, .data]) { result in
            do { try chat.open(result.get()) } catch { chat.problem = error.localizedDescription }
        }
        .sheet(isPresented: $chat.pasting) {
            NavigationStack {
                VStack {
                    TextEditor(text: $chat.source).font(.body.monospaced())
                        .autocorrectionDisabled()
                    if let message = chat.problem { Text(message).foregroundStyle(.secondary) }
                }
                .padding()
                .navigationTitle("Paste a Tiny reply")
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Cancel") { chat.pasting = false }
                    }
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Open") { chat.show(chat.source) }
                    }
                }
            }
            #if os(macOS)
                .frame(width: 480, height: 360)
            #endif
        }
    }

    private var offline: Bool {
        #if os(macOS)
            chat.agent == nil
        #else
            true
        #endif
    }

    private var composer: some View {
        VStack(alignment: .leading, spacing: 9) {
            if let message = chat.problem {
                Text(message).foregroundStyle(.orange).font(.callout)
            }
            HStack {
                #if os(macOS)
                    if let agent = chat.agent {
                        Label(agent.workspace.lastPathComponent, systemImage: "folder")
                            .lineLimit(1).help(agent.workspace.path)
                        Text("· Commands off")
                    } else {
                        Text("Offline review")
                    }
                #else
                    Text("Offline review")
                #endif
                Spacer()
                Button("Copy draft", systemImage: "doc.on.doc") {
                    #if os(macOS)
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(chat.draft, forType: .string)
                    #else
                        UIPasteboard.general.string = chat.draft
                    #endif
                }.buttonStyle(.borderless).disabled(chat.draft.isEmpty)
            }.font(.caption).foregroundStyle(.secondary)
            HStack(alignment: .bottom) {
                TextField("Write or edit a draft", text: $chat.draft, axis: .vertical)
                    .textFieldStyle(.plain).lineLimit(1...7).padding(12)
                    .background(.background, in: RoundedRectangle(cornerRadius: 14))
                    .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(.quaternary))
                    .disabled(chat.running != nil)
                #if os(macOS)
                    if let task = chat.running {
                        Button("Stop", systemImage: "stop.fill") { task.cancel() }
                            .keyboardShortcut(.cancelAction)
                    } else if chat.agent != nil {
                        Button("Send", systemImage: "arrow.up", action: chat.send)
                            .buttonStyle(.borderedProminent).controlSize(.large)
                            .keyboardShortcut(.return, modifiers: .command)
                            .disabled(chat.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                #endif
            }
        }
        .frame(maxWidth: 680).padding().frame(maxWidth: .infinity)
        .background(.regularMaterial)
    }

    #if os(macOS)
        private func connect() {
            guard let url = Bundle.main.url(forAuxiliaryExecutable: "tny") else {
                chat.problem = "The Tiny executable is missing from this app."
                return
            }
            let directory = NSOpenPanel()
            directory.canChooseFiles = false
            directory.canChooseDirectories = true
            directory.message =
                "Start a new session in a trusted workspace. Tiny uses its instructions and configured provider. The current draft stays unsent."
            directory.prompt = "Start session"
            guard directory.runModal() == .OK, let workspace = directory.url else { return }
            chat.connect(LocalAgent(executable: url, workspace: workspace))
        }
    #endif
}
