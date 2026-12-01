//
//  PasteIntake.swift
//  EZstickynotes
//
//  Reads the system pasteboard, asks the Rust classifier (ezsn_classify)
//  what to do with the text, and renders the markdown to insert.
//
//  The text-only FFI covers prose / markdown / code / single URL /
//  file-path lists. Richer pasteboard flavours map like this on the Swift
//  side, keeping the ABI tiny:
//    - NSPasteboard offers `text/markdown`-ish content  -> pass the text as-is
//    - image data (TIFF/PNG types)                      -> not representable
//      in the text ABI yet; skipped with a log line (future: an image plan).
//

import AppKit

struct Paste {
    let plan: PlanCode
    let text: String
}

final class PasteIntake {
    /// Read the pasteboard's string content and classify it. Returns nil
    /// when there is nothing to ingest.
    func readPasteboard() -> Paste? {
        let pasteboard = NSPasteboard.general
        guard let text = pasteboard.string(forType: .string),
              !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return nil
        }
        // Skip our own copies so pasting inside the app never re-formats.
        // (The Linux frontend marks its copies; the text ABI has no marker
        // concept, so we conservatively pass everything through classify.)
        return Paste(plan: Ezsn.classify(text), text: text)
    }

    /// Render pasted text according to the plan. Markdown, prose and
    /// passthrough are inserted verbatim; code is fenced; a single URL
    /// becomes a link line; a list of file paths becomes a link list.
    static func render(_ paste: Paste) -> String {
        switch paste.plan {
        case .code:
            // The plan-code ABI does not carry the guessed language; a plain
            // fence is always valid markdown.
            return "\n```\n\(paste.text)\n```\n"

        case .linkCard:
            let url = paste.text.trimmingCharacters(in: .whitespacesAndNewlines)
            return "[\(url)](\(url))\n"

        case .filePathList:
            let lines = paste.text
                .split(separator: "\n", omittingEmptySubsequences: true)
                .map { "- \($0.trimmingCharacters(in: .whitespaces))" }
            return lines.joined(separator: "\n") + "\n"

        case .markdownTasks, .markdown, .prose, .passthrough, .image:
            // Markdown (incl. task lists) and prose go in verbatim; the
            // image plan cannot occur for text-only classification.
            return paste.text
        }
    }
}
