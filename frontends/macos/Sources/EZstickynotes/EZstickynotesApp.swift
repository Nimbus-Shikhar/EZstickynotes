//
//  EZstickynotesApp.swift
//  EZstickynotes
//
//  App entry point. The reminder scheduler starts from the application
//  delegate (not from a view `.task`) so it keeps running independently of
//  the window lifecycle.
//

import SwiftUI

@main
struct EZstickynotesApp: App {
    @StateObject private var store: NoteStore
    @StateObject private var scheduler: ReminderScheduler
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate

    init() {
        let store = NoteStore()
        let scheduler = ReminderScheduler()
        _store = StateObject(wrappedValue: store)
        _scheduler = StateObject(wrappedValue: scheduler)
        // Hand the scheduler to the delegate; it starts on launch.
        AppDelegate.pendingScheduler = scheduler
    }

    var body: some Scene {
        WindowGroup("EZstickynotes") {
            NotesView()
                .environmentObject(store)
                .frame(minWidth: 640, minHeight: 420)
        }
        // Sticky notes have no chrome to speak of; the window style in
        // NoteWindow.swift does the per-window work (floating level,
        // all-spaces collection behavior, transparent titlebar).
        .windowStyle(.hiddenTitleBar)
        .windowResizability(.contentMinSize)
    }
}

/// Starts the reminder poller once the app is fully launched.
final class AppDelegate: NSObject, NSApplicationDelegate {
    static var pendingScheduler: ReminderScheduler?

    func applicationDidFinishLaunching(_ notification: Notification) {
        // Poll every 60 s; also fires one immediate tick at launch so
        // reminders that came due while the app was closed appear promptly.
        Self.pendingScheduler?.start(interval: 60)

        // Sticky-note UX: regular app (Dock icon present). Flip to
        // .accessory here if the port later wants a menu-bar-only app —
        // see ports/macos-notes.md ("Dock exclusion").
        // NSApp.setActivationPolicy(.regular)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }
}
