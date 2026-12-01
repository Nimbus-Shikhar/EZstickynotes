//
//  Bridge.swift
//  EZstickynotes
//
//  Thin, typed Swift wrapper over the ezstickynotes C ABI (see
//  Sources/CEZstickynotes/include/ezstickynotes.h).
//
//  Memory rule mirrored from the C header: every `char*` the Rust side
//  returns is OWNED BY THE CALLER and must be released with
//  `ezsn_string_free(_:)` — never with free(). Every function below does
//  exactly that via `takeString(_:)`. Borrowed `const char*` arguments are
//  copied into strdup'd buffers for the duration of the call.
//

import Foundation
import CEZstickynotes

// MARK: - Value types (decoded from the JSON strings the ABI returns)

/// Plan codes, mirroring the EZSN_PLAN_* constants in ezstickynotes.h.
enum PlanCode: Int32 {
    case passthrough    = 0 // EZSN_PLAN_PASSTHROUGH
    case prose          = 1 // EZSN_PLAN_PROSE
    case markdown       = 2 // EZSN_PLAN_MARKDOWN
    case markdownTasks  = 3 // EZSN_PLAN_MARKDOWN_TASKS
    case code           = 4 // EZSN_PLAN_CODE
    case linkCard       = 5 // EZSN_PLAN_LINK_CARD
    case filePathList   = 6 // EZSN_PLAN_FILE_PATH_LIST
    case image          = 7 // EZSN_PLAN_IMAGE (not reachable via text API)
}

/// One row of `ezsn_list_notes` (note bodies are not included).
struct NoteSummary: Codable, Identifiable, Equatable {
    let id: String
    let title: String
    let color: String
    let pinned: Bool
    let created: String
    let modified: String
    let remind: [String]
}

/// Full note from `ezsn_load_note`.
struct NoteDetail: Codable {
    let id: String
    let title: String
    let color: String
    let pinned: Bool
    let locked: Bool
    let tags: [String]
    let remind: [String]
    let created: String
    let modified: String
    let body: String
}

/// One due event from `ezsn_scheduler_tick`.
struct ScheduledEvent: Codable {
    let key: String        // dedup key, e.g. "<id>:reminder:<at>"
    let kind: String       // "reminder" | "due"
    let noteId: String
    let title: String
    let text: String?      // set for kind == "due"
    let at: String?        // set for kind == "reminder"
    let due: String?       // set for kind == "due"
}

// MARK: - The bridge

enum Ezsn {
    private static let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }()

    // MARK: memory helpers

    /// Take ownership of a Rust-returned C string and free it properly.
    private static func takeString(_ ptr: UnsafeMutablePointer<CChar>?) -> String? {
        guard let ptr else { return nil }
        defer { ezsn_string_free(ptr) }
        return String(cString: ptr)
    }

    /// Copy Swift strings into NUL-terminated buffers for one FFI call,
    /// forwarding the closure's return value to the caller.
    private static func withCStrings<T>(
        _ values: [String?],
        _ body: ([UnsafePointer<CChar>?]) throws -> T
    ) rethrows -> T {
        let buffers: [UnsafeMutablePointer<CChar>?] = values.map { $0.flatMap(strdup) }
        defer { for b in buffers { free(b) } }
        return try body(buffers.map { $0.map { UnsafePointer($0) } })
    }

    private static func decode<T: Decodable>(_ type: T.Type, from json: String) -> T? {
        try? decoder.decode(type, from: Data(json.utf8))
    }

    // MARK: lifecycle / storage

    /// Point the store at a notes directory (nil = default location).
    static func setNotesDir(_ path: String?) {
        withCStrings([path]) { args in
            ezsn_set_notes_dir(args[0])
        }
    }

    static func notesDir() -> String {
        takeString(ezsn_notes_dir()) ?? ""
    }

    // MARK: notes

    static func listNotes() -> [NoteSummary] {
        guard let json = takeString(ezsn_list_notes()) else { return [] }
        return decode([NoteSummary].self, from: json) ?? []
    }

    static func loadNote(id: String) -> NoteDetail? {
        guard let json = withCStrings([id], { takeString(ezsn_load_note($0[0])) }) else {
            return nil
        }
        return decode(NoteDetail.self, from: json)
    }

    /// Create (id empty/nil) or update a note. Returns the id actually used.
    /// `remind == nil` leaves the reminder list untouched; a non-nil array
    /// replaces it.
    @discardableResult
    static func saveNote(id: String?, body: String, remind: [String]?) -> String? {
        let remindJSON: String?? = remind.map { dates in
            (try? JSONEncoder().encode(dates)).flatMap { String(data: $0, encoding: .utf8) }
        }
        let effectiveRemind = remindJSON.flatMap { $0 } // nil inner = encoding failed
        return withCStrings([id, body, effectiveRemind]) { args in
            takeString(ezsn_save_note(args[0], args[1], args[2]))
        }
    }

    // MARK: reminders

    static func tick() -> [ScheduledEvent] {
        guard let json = takeString(ezsn_scheduler_tick()) else { return [] }
        return decode([ScheduledEvent].self, from: json) ?? []
    }

    static func markFired(_ key: String) {
        withCStrings([key]) { args in
            // C signature takes const char*; NULL would be a no-op anyway.
            ezsn_mark_fired(args[0])
        }
    }

    // MARK: smart paste

    static func classify(_ text: String) -> PlanCode {
        let raw = withCStrings([text]) { args in
            ezsn_classify(args[0])
        }
        return PlanCode(rawValue: raw) ?? .passthrough
    }

    static func threshold(_ key: Int32) -> Double {
        ezsn_get_threshold(key)
    }
}
