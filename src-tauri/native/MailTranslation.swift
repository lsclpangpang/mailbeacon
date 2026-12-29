// A session on macOS 15 is scoped to a SwiftUI view. Mount the view on the
// reader window for the lifetime of a request, including Apple's download UI.
import AppKit
import NaturalLanguage
import SwiftUI
import Translation

@_cdecl("mb_translation_available")
public func translationAvailable() -> Bool {
    if #available(macOS 15, *) { return true }
    return false
}

@_cdecl("mb_translation_language")
public func translationLanguage(_ sample: UnsafePointer<CChar>, _ output: UnsafeMutablePointer<CChar>, _ capacity: Int) {
    let language = NLLanguageRecognizer.dominantLanguage(for: String(cString: sample))?.rawValue ?? "und"
    _ = language.withCString { strlcpy(output, $0, capacity) }
}

public typealias TranslationCallback = @convention(c) (UInt64, UnsafePointer<CChar>?) -> Void

private struct Input: Decodable {
    let source: String
    let texts: [String]
}

@available(macOS 15, *)
@MainActor
private final class Job {
    static var current: Job?
    let id: UInt64
    let reply: TranslationCallback
    weak var host: NSView?

    init(id: UInt64, reply: @escaping TranslationCallback) {
        self.id = id
        self.reply = reply
    }

    func finish(_ result: String? = nil) {
        guard Job.current === self else { return }
        Job.current = nil
        host?.removeFromSuperview()
        if let result {
            result.withCString { reply(id, $0) }
        } else {
            reply(id, nil)
        }
    }
}

@available(macOS 15, *)
private struct TranslationView: View {
    let job: Job
    let input: Input

    var body: some View {
        let source = input.source == "und" ? nil : Locale.Language(identifier: input.source)
        let target = Locale.Language(identifier: "zh-Hans")
        Color.clear.frame(width: 1, height: 1).allowsHitTesting(false)
            .translationTask(source: source, target: target) { session in
                do {
                    var translated = [String]()
                    // Keep the session open across batches. translations(from:)
                    // returns in request order, unlike the streaming variant.
                    for start in stride(from: 0, to: input.texts.count, by: 32) {
                        try Task.checkCancellation()
                        let batch = input.texts[start..<min(start + 32, input.texts.count)]
                        let requests = batch.map { TranslationSession.Request(sourceText: $0) }
                        let results = try await session.translations(from: requests)
                        translated.append(contentsOf: results.map { $0.targetText })
                    }
                    try Task.checkCancellation()
                    let data = try JSONEncoder().encode(translated)
                    await MainActor.run { job.finish(String(decoding: data, as: UTF8.self)) }
                } catch {
                    await MainActor.run { job.finish() }
                }
            }
    }
}

// Both window functions are called on the Tauri main thread. Neither the
// borrowed NSWindow pointer nor the JSON buffer escapes this call.
@_cdecl("mb_translate")
@MainActor
public func translateMail(_ window: UnsafeMutableRawPointer, _ id: UInt64,
                          _ json: UnsafePointer<CChar>, _ reply: @escaping TranslationCallback) {
    guard #available(macOS 15, *),
          let content = Unmanaged<NSWindow>.fromOpaque(window).takeUnretainedValue().contentView,
          let input = try? JSONDecoder().decode(Input.self, from: Data(bytes: json, count: strlen(json))) else {
        reply(id, nil)
        return
    }
    Job.current?.finish()
    let job = Job(id: id, reply: reply)
    let host = NSHostingView(rootView: TranslationView(job: job, input: input))
    host.frame = NSRect(x: 0, y: 0, width: 1, height: 1)
    Job.current = job
    job.host = host
    content.addSubview(host)
}

@_cdecl("mb_cancel_translation")
@MainActor
public func cancelTranslation(_ id: UInt64) {
    if #available(macOS 15, *), let job = Job.current, job.id == id { job.finish() }
}
