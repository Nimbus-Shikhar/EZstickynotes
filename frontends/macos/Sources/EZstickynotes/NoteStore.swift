//
//  NoteStore.swift
//  EZstickynotes
//
//  The SwiftUI-facing model over the FFI: the note list, the selected note,
//  and debounced saves. All persistence goes through Ezsn (the Rust core);
//  this class holds no state of its own beyond UI bookkeeping.
//

import Foundation
import Combine

@MainActor
final class NoteStore: ObservableObject {
    @Published var notes: [NoteSummary] = []
    @Published var selectedID: String?
    @Published var alwaysOnTop = false

    /// Reminders of the currently edited note, preserved across saves
    /// (the text-only FFI does not edit them; the reminder field is kept
    /// byte-for-byte until a future ABI call manages it).
    private(set) var currentRemind: [String] = []

    /// True while a draft is being loaded, so editor `onChange` doesn't
    /// schedule a redundant save of identical content.
    private(set) var loadingDraft = false

    // MARK: list

    func reload() {
        notes = Ezsn.listNotes()
        if selectedID == nil || !notes.contains(where: { $0.id == selectedID }) {
            selectedID = notes.first?.id
        }
    }

    // MARK: selection / editor binding

    /// Load a note's body into the editor (also caches its reminders).
    /// Returns the body, or "" when nothing is selected / not found.
    @discardableResult
    func loadDraft(for id: String?) -> String {
        loadingDraft = true
        defer { loadingDraft = false }
        guard let id, let detail = Ezsn.loadNote(id: id) else {
            currentRemind = []
            return ""
        }
        currentRemind = detail.remind
        return detail.body
    }

    /// Debounced save of the editor contents for the selected note.
    func saveDraft(_ body: String, for id: String?) {
        guard !loadingDraft else { return }
        let remind = currentRemind.isEmpty ? nil : currentRemind
        let savedID = Ezsn.saveNote(id: id, body: body, remind: remind)
        // A brand-new note comes back with its fresh ULID: select it and
        // refresh the list so the new title shows up.
        if savedID != id {
            selectedID = savedID
        }
        reload()
    }

    // MARK: actions

    func createNote(body: String = "# New note\n") {
        if let id = Ezsn.saveNote(id: nil, body: body, remind: nil) {
            selectedID = id
            reload()
        }
    }
}
