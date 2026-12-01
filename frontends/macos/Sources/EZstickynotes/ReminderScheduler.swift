//
//  ReminderScheduler.swift
//  EZstickynotes
//
//  Polls the Rust scheduler (`ezsn_scheduler_tick`) every 60 s via Timer and
//  surfaces each due event as a UNUserNotification. An event's dedup key is
//  persisted back into the Rust core with `ezsn_mark_fired` only after the
//  OS accepts the notification, so undelivered reminders retry on the next
//  app launch (the Rust side dedups per-session in memory either way).
//
//  NOTE: UNUserNotificationCenter requires a bundled, code-signed .app (a
//  bare `swift run` executable has no bundle ID and will trap). Build and
//  run through Scripts/make-app.sh — see BRIDGE.md.
//

import Foundation
import UserNotifications

@MainActor
final class ReminderScheduler: ObservableObject {
    private var timer: Timer?
    private(set) var authorized = false

    /// Start (or restart) polling. Idempotent while already running.
    func start(interval: TimeInterval = 60) {
        guard timer == nil else { return }
        requestAuthorization()
        tick()
        let timer = Timer.scheduledTimer(withTimeInterval: interval, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick() }
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    func stop() {
        timer?.invalidate()
        timer = nil
    }

    // MARK: tick

    private func tick() {
        for event in Ezsn.tick() {
            deliver(event)
        }
    }

    private func deliver(_ event: ScheduledEvent) {
        let content = UNMutableNotificationContent()
        content.title = event.title.isEmpty ? "EZstickynotes" : event.title
        switch event.kind {
        case "due":
            content.body = event.text ?? "Task due"
            if let due = event.due {
                content.subtitle = "Due \(due)"
            }
        default:
            content.body = "Reminder"
            if let at = event.at {
                content.subtitle = "At \(at)"
            }
        }
        content.sound = .default
        content.userInfo = ["key": event.key, "noteId": event.noteId]

        // Use the dedup key as the notification identifier so re-delivery
        // of the same event replaces instead of stacks.
        let request = UNNotificationRequest(identifier: event.key, content: content, trigger: nil)
        let center = UNUserNotificationCenter.current()
        center.add(request) { error in
            if error == nil {
                // Persist only after the OS accepted the notification.
                Ezsn.markFired(event.key)
            } else if let error {
                NSLog("ezstickynotes: notification for %@ failed: %@", event.key, error.localizedDescription)
            }
        }
    }

    // MARK: permission

    /// Triggers the system permission prompt on first launch; afterwards
    /// this just reports the existing setting.
    private func requestAuthorization() {
        UNUserNotificationCenter.current()
            .requestAuthorization(options: [.alert, .sound, .badge]) { [weak self] granted, _ in
                Task { @MainActor in self?.authorized = granted }
            }
    }
}
