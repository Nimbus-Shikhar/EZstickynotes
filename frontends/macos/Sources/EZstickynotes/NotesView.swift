//
//  NotesView.swift
//  EZstickynotes
//
//  List + editor. The editor binds directly to the note's markdown body;
//  edits are debounced (500 ms) into ezsn_save_note. The window chrome
//  (floating level, all-spaces, transparent titlebar, always-on-top) is
//  applied through WindowAccessor/NoteWindowStyle.
//

import SwiftUI

struct NotesView: View {
    @EnvironmentObject private var store: NoteStore

    @State private var draft = ""
    @State private var saveTask: Task<Void, Never>?
    @State private var pasteIntake = PasteIntake()

    var body: some View {
        NavigationSplitView {
            sidebar
        } detail: {
            editor
        }
        .navigationSplitViewStyle(.balanced)
        .onAppear {
            store.reload()
            loadSelected()
        }
        .onChange(of: store.selectedID) { _, newID in
            loadSelected(reloadingFor: newID)
        }
        // Sticky-note window chrome + always-on-top toggle. The closure
        // re-runs on every update, so toggling `alwaysOnTop` re-applies.
        .background(
            WindowAccessor { window in
                guard let window else { return }
                NoteWindowStyle.apply(to: window, alwaysOnTop: store.alwaysOnTop)
            }
        )
        .toolbar {
            ToolbarItemGroup {
                Button {
                    store.createNote()
                } label: {
                    Label("New Note", systemImage: "square.and.pencil")
                }
                .keyboardShortcut("n", modifiers: .command)
                .help("Create a new note")

                Button {
                    smartPaste()
                } label: {
                    Label("Smart Paste", systemImage: "doc.on.clipboard")
                }
                .keyboardShortcut("v", modifiers: [.command, .shift])
                .help("Smart paste: classify clipboard text via the Rust core")

                Spacer()

                Toggle(isOn: $store.alwaysOnTop) {
                    Label("Always on Top", systemImage: "pin")
                }
                .toggleStyle(.button)
                .help("Keep this window above all others")
            }
        }
    }

    // MARK: subviews

    private var sidebar: some View {
        List(selection: $store.selectedID) {
            ForEach(store.notes) { note in
                NoteRow(note: note)
                    .tag(note.id)
            }
        }
        .listStyle(.sidebar)
        .overlay {
            if store.notes.isEmpty {
                ContentUnavailableView(
                    "No notes yet",
                    systemImage: "note.text",
                    description: Text("Create one with ⌘N")
                )
            }
        }
    }

    private var editor: some View {
        TextEditor(text: $draft)
            .font(.system(size: 13, design: .monospaced))
            .scrollContentBackground(.hidden)
            .padding(8)
            .onChange(of: draft) { _, newValue in
                scheduleSave(newValue)
            }
            .overlay {
                if store.selectedID == nil {
                    ContentUnavailableView(
                        "No note selected",
                        systemImage: "cursorarrow.click.2"
                    )
                }
            }
    }

    private struct NoteRow: View {
        let note: NoteSummary

        var body: some View {
            HStack(spacing: 8) {
                Circle()
                    .fill(Self.color(named: note.color))
                    .frame(width: 8, height: 8)
                VStack(alignment: .leading, spacing: 2) {
                    Text(note.title)
                        .lineLimit(1)
                        .font(.body)
                    Text(Self.fmt(note.modified))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                if !note.remind.isEmpty {
                    Image(systemName: "bell.fill")
                        .font(.caption)
                        .foregroundStyle(.orange)
                }
            }
            .padding(.vertical, 2)
        }

        static func color(named name: String) -> Color {
            switch name {
            case "yellow": .yellow
            case "mint":   .mint
            case "sky":    .cyan
            case "lilac":  .purple
            case "rose":   .pink
            case "peach":  .orange
            case "slate":  .gray
            default:       .yellow
            }
        }

        static func fmt(_ rfc3339: String) -> String {
            let parser = ISO8601DateFormatter()
            if let date = parser.date(from: rfc3339) {
                return date.formatted(date: .abbreviated, time: .shortened)
            }
            return rfc3339
        }
    }

    // MARK: actions

    private func loadSelected(reloadingFor id: String? = nil) {
        draft = store.loadDraft(for: id ?? store.selectedID)
    }

    /// Debounce editor edits into a single save 500 ms after typing stops.
    private func scheduleSave(_ text: String) {
        guard !store.loadingDraft else { return }
        saveTask?.cancel()
        let id = store.selectedID
        saveTask = Task { [weak store] in
            try? await Task.sleep(nanoseconds: 500_000_000)
            guard !Task.isCancelled else { return }
            store?.saveDraft(text, for: id)
        }
    }

    /// Smart paste: classify the pasteboard through the Rust core and
    /// insert the transformed markdown at the end of the note.
    /// (A caret-accurate insertion needs AppKit text-view plumbing; this
    /// skeleton appends, which is honest and lossless.)
    private func smartPaste() {
        guard let paste = pasteIntake.readPasteboard() else { return }
        let rendered = PasteIntake.render(paste)
        if !draft.isEmpty && !draft.hasSuffix("\n") {
            draft += "\n"
        }
        draft += rendered
        // The editor's onChange schedules the save.
    }
}
