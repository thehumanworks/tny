import Charts
import SwiftUI

struct IntegerControl: View {
    let label: String
    let lower, upper, current: Int
    let update: (Int) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            LabeledContent(label, value: String(current)).monospacedDigit()
            if lower < upper {
                Slider(
                    value: Binding(get: { Double(current) }, set: { update(Int($0.rounded())) }),
                    in: Double(lower)...Double(upper), step: 1
                ) { Text(label) }
                .labelsHidden()
            }
        }
    }
}

struct Plot: View {
    let values: [Double]
    var labels: [String] = []
    var bars = false
    var unit = ""

    var body: some View {
        // Keep chart coordinates finite even for very large signed samples.
        let scale = values.map(abs).max() ?? 0
        let divisor = scale > 0 ? scale : 1
        Chart(values.indices, id: \.self) { index in
            let x = PlottableValue.value("Sample", index)
            let y = PlottableValue.value("Relative value", values[index] / divisor)
            if bars {
                BarMark(x: x, y: y).cornerRadius(3)
            } else if values.count == 1 {
                PointMark(x: x, y: y)
            } else {
                LineMark(x: x, y: y)
            }
        }
        .chartXAxis(.hidden).chartYAxis(.hidden)
        .foregroundStyle(Color.accentColor)
        .frame(height: 92)
        if bars {
            ForEach(values.indices, id: \.self) { i in
                LabeledContent(labels[i], value: "\(values[i].formatted()) \(unit)")
            }.font(.caption.monospacedDigit())
        } else if let low = values.min(), let high = values.max() {
            Text("Min \(low.formatted()) · Max \(high.formatted()) \(unit)")
                .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
        }
    }
}

struct Prose: View {
    let text: String

    var body: some View {
        // Keep examples, paths and links inert. Render document titles without
        // treating arbitrary response text as actions or opening remote URLs.
        let lines = text.trimmingCharacters(in: .whitespacesAndNewlines)
            .split(separator: "\n", maxSplits: 1)
        if let title = lines.first, title.hasPrefix("## ") {
            Text(verbatim: String(title.dropFirst(3))).font(.title2.weight(.semibold))
            if lines.count > 1 { Text(verbatim: String(lines[1])) }
        } else {
            Text(verbatim: text.trimmingCharacters(in: .whitespacesAndNewlines))
        }
    }
}

struct DocumentView: View {
    let nodes: [Node]
    let form: FormState
    let send: (GestureRequest) -> Void

    var body: some View {
        ForEach(nodes.indices, id: \.self) { i in
            component(nodes[i])
        }
    }

    @ViewBuilder private func component(_ node: Node) -> some View {
        let attrs = node.attrs
        let value = form.values[node.key] ?? .empty
        let children = DocumentView(nodes: node.children, form: form, send: send)
        let set: (Field) -> Void = {
            send(GestureRequest(op: "set", form: form.index, id: node.key, value: $0))
        }
        switch node.kind {
        case "markdown": Prose(text: node.text)
        case "text":
            Text(verbatim: node.text)
                .fontWeight(attrs["weight"] == "bold" ? .bold : .regular)
                .foregroundStyle(
                    attrs["tone"] == "accent"
                        ? Color.accentColor : attrs["tone"] == "muted" ? Color.secondary : Color.primary)
        case "stack", "row":
            let gap = CGFloat(Int(attrs["gap"] ?? "") ?? 1) * 10
            if node.kind == "row" {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: gap) { children }.fixedSize(horizontal: true, vertical: false)
                    VStack(alignment: .leading, spacing: gap) { children }
                }
            } else {
                VStack(alignment: .leading, spacing: gap) { children }
            }
        case "box", "form":
            VStack(alignment: .leading, spacing: 14) {
                if let title = attrs["title"] { Text(title).font(.headline) }
                children
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding()
            .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 14))
        case "divider": Divider()
        case "image": Label(attrs["alt"] ?? "Image", systemImage: "photo").foregroundStyle(.secondary)
        case "progress": ProgressView(node.label, value: Double(attrs["value"] ?? ""), total: 100)
        case "when":
            if form.values[attrs["for"] ?? ""] == .flag(true) { children }
        case "output": Text((form.values[attrs["for"] ?? ""] ?? .empty).label).monospacedDigit()
        case "input":
            LabeledContent(node.label) {
                TextField(
                    node.label,
                    text: Binding(
                        get: { value == .empty ? "" : value.label },
                        set: { set(.text($0)) })
                )
                .textFieldStyle(.roundedBorder)
            }
        case "check":
            Toggle(node.text, isOn: Binding(get: { value == .flag(true) }, set: { set(.flag($0)) }))
        case "slider":
            if let min = Int(attrs["min"] ?? ""), let max = Int(attrs["max"] ?? "") {
                IntegerControl(label: node.label, lower: min, upper: max, current: Int(value.label) ?? min) {
                    set(.number($0))
                }
            }
        case "choice":
            selection(
                node.label, ids: node.children.map { $0.attrs["value"] ?? "" },
                labels: node.children.map(\.text), value: value, optional: true, set: set)
        case "series":
            if let samples = node.samples, let ids = node.ids {
                let unit = attrs["unit"] ?? ""
                Text(node.label).font(.headline)
                Plot(values: samples, labels: ids, bars: attrs["mode"] == "bars", unit: unit)
                if attrs["id"] != nil {
                    selection(
                        "Sample", ids: ids,
                        labels: ids.indices.map { "\(ids[$0]) · \(samples[$0].formatted()) \(unit)" },
                        value: value, set: set)
                }
            } else {
                Label("Local data unavailable · \(node.label)", systemImage: "chart.xyaxis.line")
            }
        case "button":
            let button = Button(node.text) {
                send(GestureRequest(op: "press", form: form.index, id: node.key))
            }
            if attrs["variant"] == "secondary" || attrs["action"] != "submit" {
                button.buttonStyle(.bordered)
            } else {
                button.buttonStyle(.borderedProminent)
            }
        default: EmptyView()
        }
    }

    private func selection(
        _ label: String, ids: [String], labels: [String],
        value: Field, optional: Bool = false, set: @escaping (Field) -> Void
    ) -> some View {
        // Indices preserve byte-distinct IDs that compare equal in Swift.
        let selected = ids.firstIndex { value != .empty && $0.utf8.elementsEqual(value.label.utf8) } ?? -1
        return Picker(
            label,
            selection: Binding(
                get: { selected },
                set: { i in
                    if ids.indices.contains(i) { set(.text(ids[i])) } else if optional { set(.empty) }
                })
        ) {
            if optional || selected == -1 { Text(optional ? "No selection" : "Choose…").tag(-1) }
            ForEach(ids.indices, id: \.self) { Text(labels[$0]).tag($0) }
        }
    }
}
