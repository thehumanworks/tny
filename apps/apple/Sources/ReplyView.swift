import SwiftUI

struct ReplyView: View {
    @ObservedObject var reply: Reply
    let stage: (String, String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            ForEach(reply.blocks.indices, id: \.self) { i in
                switch reply.blocks[i] {
                case .prose(let text):
                    Prose(text: text).textSelection(.enabled)
                case .form(let form):
                    DocumentView(nodes: form.nodes, form: form, send: send)
                        .disabled(!form.live || !reply.active)
                case .card(let card):
                    LiveCard(card: card, send: send).disabled(!reply.active)
                }
            }
            if let problem = reply.problem {
                Label(problem, systemImage: "exclamationmark.circle")
                    .font(.callout).foregroundStyle(.orange)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func send(_ request: GestureRequest) {
        do {
            reply.problem = nil
            if let draft = try reply.interact(request) {
                stage(draft, request.card == nil ? "form-\(request.form ?? 0)" : "cards")
            }
        } catch { reply.problem = error.localizedDescription }
    }
}

private struct LiveCard: View {
    let card: Card
    let send: (GestureRequest) -> Void

    private var tint: Color {
        switch card.accent {
        case "mint": .teal
        case "amber": .orange
        case "lilac": .purple
        case "rose": .pink
        default: .blue
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: card.density == "roomy" ? 20 : 12) {
            HStack {
                Text(card.title).font(.title3.weight(.semibold))
                Spacer()
                if !card.badge.isEmpty {
                    Text(card.badge).font(.caption.bold()).foregroundStyle(tint)
                        .padding(.horizontal, 9).padding(.vertical, 5)
                        .background(tint.opacity(0.11), in: Capsule())
                }
            }
            if !card.metrics.isEmpty {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 110), alignment: .leading)]) {
                    ForEach(card.metrics.indices, id: \.self) { i in
                        VStack(alignment: .leading, spacing: 3) {
                            Text(card.metrics[i][0]).font(.caption).foregroundStyle(.secondary)
                            Text(card.metrics[i][1]).font(.title2.bold().monospacedDigit())
                        }
                    }
                }
            }
            if !card.trend.isEmpty {
                Plot(values: card.trend, unit: card.units["trend"] ?? "")
            }
            if !card.bars.isEmpty {
                Plot(
                    values: card.bars.map(\.value), labels: card.bars.map(\.label), bars: true,
                    unit: card.units["bars"] ?? "")
            }
            if let progress = card.progress {
                ProgressView(value: progress, total: 100).accessibilityLabel("Progress")
            }
            details
            if !card.text.isEmpty { Text(card.text).textSelection(.enabled) }
            controls
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(18)
        .background(tint.opacity(0.055), in: RoundedRectangle(cornerRadius: 18))
        .overlay(RoundedRectangle(cornerRadius: 18).strokeBorder(tint.opacity(0.22)))
        .tint(tint)
    }

    @ViewBuilder private var details: some View {
        ForEach(card.steps.indices, id: \.self) { i in
            let step = card.steps[i]
            let symbols = [
                "done": "checkmark.circle.fill", "active": "circle.dotted",
                "blocked": "exclamationmark.circle.fill",
            ]
            Label(step[0], systemImage: symbols[step[1]] ?? "circle")
                .accessibilityValue(step[1])
        }
        if !card.table.isEmpty {
            ScrollView(.horizontal) {
                Grid(alignment: .leading, horizontalSpacing: 20, verticalSpacing: 8) {
                    ForEach(card.table.indices, id: \.self) { row in
                        GridRow {
                            ForEach(card.table[row].indices, id: \.self) { column in
                                Text(card.table[row][column]).fontWeight(row == 0 ? .bold : .regular)
                            }
                        }
                    }
                }.font(.callout.monospacedDigit()).textSelection(.enabled)
            }
        }
    }

    @ViewBuilder private var controls: some View {
        ForEach(card.checks) { item in
            Toggle(item.label, isOn: Binding(get: { item.checked }, set: { set(item.id, .flag($0)) }))
        }
        if let slider = card.slider {
            IntegerControl(label: slider.label, lower: slider.min, upper: slider.max, current: slider.value) {
                set(slider.id, .number($0))
            }
        }
        ForEach(card.choices) { item in
            Button {
                set(item.id, .empty)
            } label: {
                Label(item.label, systemImage: item.selected ? "checkmark.circle.fill" : "circle")
            }
            .buttonStyle(.bordered).help(item.reply).accessibilityHint(item.reply)
        }
    }

    private func set(_ id: String, _ value: Field) {
        send(GestureRequest(op: "card", card: card.id, id: id, value: value))
    }
}
