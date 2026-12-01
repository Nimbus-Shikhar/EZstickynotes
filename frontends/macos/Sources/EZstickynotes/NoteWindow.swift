//
//  NoteWindow.swift
//  EZstickynotes
//
//  Sticky-note window chrome, mirroring the Linux frontends' layer-shell
//  behaviour: the window floats above normal windows, joins every Space
//  (and fullscreen Spaces), and has a transparent/hidden titlebar so the
//  note content is the chrome. An always-on-top toggle switches between
//  the floating and normal window levels.
//

import AppKit
import SwiftUI

enum NoteWindowStyle {
    /// Apply the sticky-note chrome. Idempotent: safe to call again every
    /// time the always-on-top toggle changes.
    static func apply(to window: NSWindow, alwaysOnTop: Bool) {
        // Transparent titlebar: content runs under the titlebar area.
        window.styleMask.insert(.fullSizeContentView)
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden

        // Drag by grabbing anywhere on the (transparent) background.
        window.isMovableByWindowBackground = true
        window.isReleasedWhenClosed = false

        // Present on every Space, including fullscreen Spaces, without
        // activating the whole app when clicked.
        window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]

        // Always-on-top toggle: floating level vs normal level.
        window.level = alwaysOnTop ? .floating : .normal
    }
}

/// Hands the hosting `NSWindow` of a SwiftUI view to a closure. Re-invokes
/// the closure on every SwiftUI update, so style re-application (e.g. after
/// the always-on-top toggle changes) just works.
struct WindowAccessor: NSViewRepresentable {
    let onChange: (NSWindow?) -> Void

    func makeNSView(context: Context) -> NSView {
        let view = TrackedView()
        view.onChange = onChange
        return view
    }

    func updateNSView(_ view: NSView, context: Context) {
        guard let view = view as? TrackedView else { return }
        view.onChange = onChange
        view.notify()
    }

    private final class TrackedView: NSView {
        var onChange: (NSWindow?) -> Void = { _ in }

        override func viewDidMoveToWindow() {
            notify()
        }

        func notify() {
            onChange(window)
        }
    }
}
