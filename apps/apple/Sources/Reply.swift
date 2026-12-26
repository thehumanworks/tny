import Combine
import Foundation

struct ClientError: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

enum Field: Codable, Equatable {
    case text(String)
    case number(Int)
    case flag(Bool)
    case empty

    init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() {
            self = .empty
        } else if let v = try? c.decode(Bool.self) {
            self = .flag(v)
        } else if let v = try? c.decode(Int.self) {
            self = .number(v)
        } else {
            self = .text(try c.decode(String.self))
        }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .text(let v): try c.encode(v)
        case .number(let v): try c.encode(v)
        case .flag(let v): try c.encode(v)
        case .empty: try c.encodeNil()
        }
    }

    var label: String {
        switch self {
        case .text(let v): v
        case .number(let v): String(v)
        case .flag(let v): v ? "yes" : "no"
        case .empty: "no selection"
        }
    }
}

struct Node: Decodable {
    let kind, text: String
    let attrs: [String: String]
    let children: [Node]
    let ids: [String]?
    let samples: [Double]?
    var key: String { attrs["id"] ?? attrs["action"] ?? "" }
    var label: String { attrs["label"] ?? text }
}

struct FormState: Decodable {
    let index: Int
    let live: Bool
    let nodes: [Node]
    let values: [String: Field]
}

struct Card: Decodable {
    struct Check: Decodable, Identifiable {
        let id, label: String
        let checked: Bool
    }
    struct Choice: Decodable, Identifiable {
        let id, label, reply: String
        let selected: Bool
    }
    struct Range: Decodable {
        let id, label: String
        let min, max, value: Int
    }
    struct Bar: Decodable {
        let label: String
        let value: Double
        init(from decoder: Decoder) throws {
            var pair = try decoder.unkeyedContainer()
            label = try pair.decode(String.self)
            value = try pair.decode(Double.self)
        }
    }
    let id, title, badge, accent, text, density: String
    let units: [String: String]
    let metrics, steps, table: [[String]]
    let trend: [Double]
    let bars: [Bar]
    let progress: Double?
    let checks: [Check]
    let choices: [Choice]
    let slider: Range?
}

enum Block: Decodable {
    case prose(String)
    case form(FormState)
    case card(Card)

    private enum Keys: CodingKey { case kind, text }
    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: Keys.self)
        switch try fields.decode(String.self, forKey: .kind) {
        case "prose": self = .prose(try fields.decode(String.self, forKey: .text))
        case "form": self = .form(try FormState(from: decoder))
        case "card": self = .card(try Card(from: decoder))
        default: throw ClientError("Unsupported reply block")
        }
    }
}

struct GestureRequest: Encodable {
    let op: String
    var form: Int?
    var card: String?
    var id: String?
    var value: Field?
}

// This private owner never leaves Reply. No borrowed Rust pointer is stored
// in a Swift value or captured by a view after the JSON has been decoded.
private final class NativeReply {
    let pointer: OpaquePointer
    init(_ text: String, complete: Bool, standalone: Bool) throws {
        guard text.utf8.count <= 1 << 20, !text.utf8.contains(0),
            let raw = tny_reply_open(text, complete, standalone)
        else {
            if standalone {
                throw ClientError("Invalid tny-md document. Run tny-ui check on the file for details.")
            }
            throw ClientError("Use up to 1 MiB of text with at most 32 documents and no NUL bytes.")
        }
        pointer = raw
    }
    deinit { tny_reply_close(pointer) }
}

@MainActor final class Reply: ObservableObject, Identifiable {
    private let native: NativeReply
    @Published private(set) var blocks: [Block] = []
    @Published private(set) var active: Bool
    @Published var problem: String?

    init(_ text: String, complete: Bool = true, standalone: Bool = false) throws {
        native = try NativeReply(text, complete: complete, standalone: standalone)
        active = complete
        _ = try dispatch(GestureRequest(op: "read"))
    }

    func retire() { active = false }

    func interact(_ request: GestureRequest) throws -> String? {
        guard active else { throw ClientError("This reply is read-only.") }
        return try dispatch(request)
    }

    private func dispatch(_ request: GestureRequest) throws -> String? {
        struct Snapshot: Decodable {
            let blocks: [Block]?
            let draft, error: String?
        }
        let json = String(decoding: try JSONEncoder().encode(request), as: UTF8.self)
        guard let result = tny_reply_call(native.pointer, json) else {
            active = false
            throw ClientError("This reply could not be updated.")
        }
        defer { tny_string_free(result) }
        let snapshot = try JSONDecoder().decode(
            Snapshot.self, from: Data(bytes: result, count: strlen(result)))
        if let error = snapshot.error { throw ClientError(error) }
        guard let blocks = snapshot.blocks else { throw ClientError("Missing reply blocks") }
        self.blocks = blocks
        return snapshot.draft
    }
}
