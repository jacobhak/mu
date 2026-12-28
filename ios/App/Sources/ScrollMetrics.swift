import Foundation
import OSLog
import QuartzCore
import UIKit

/// In-app scroll telemetry and `OSSignposter` intervals for the iOS transcript.
/// Metrics collection runs only when `MU_SCROLL_METRICS=1` or `MU_SCROLL_METRICS_PATH` is set.
final class ScrollMetrics: @unchecked Sendable {
    static let shared = ScrollMetrics()
    static let signposter = OSSignposter(subsystem: "dev.mu.ios", category: "TranscriptScroll")
    static let enabled: Bool = {
        let env = ProcessInfo.processInfo.environment
        return env["MU_SCROLL_METRICS"] == "1" || !(env["MU_SCROLL_METRICS_PATH"] ?? "").isEmpty
    }()

    private struct PhaseBucket {
        var samplesMs: [Double] = []
        var totalMs: Double = 0
        var maxMs: Double = 0

        mutating func add(_ ms: Double) {
            samplesMs.append(ms)
            totalMs += ms
            if ms > maxMs { maxMs = ms }
        }
    }

    private struct WindowStats {
        var frameDeltasMs: [Double] = []
        var hitchTotalMs: Double = 0
        var frameDurationS: Double = 0
        var mainTurnsMs: [Double] = []
        var phases: [String: PhaseBucket] = [:]
    }

    private let outputPath: String? = {
        let path = ProcessInfo.processInfo.environment["MU_SCROLL_METRICS_PATH"] ?? ""
        return path.isEmpty ? nil : path
    }()
    private let scenario: String = ProcessInfo.processInfo.environment["MU_SCROLL_METRICS_SCENARIO"] ?? "default"

    private var active = false
    private var scrolling = false
    private var suspended = false
    private var displayLink: CADisplayLink?
    private var lastFrameTimestamp: CFTimeInterval = 0
    private var runLoopObserver: CFRunLoopObserver?
    private var turnStart: CFTimeInterval = 0

    private var overall = WindowStats()
    private var whileScrolling = WindowStats()

    private var lastOffsetY: CGFloat?
    private var lastOffsetStep: CGFloat?
    private var lastContentHeight: CGFloat?
    private var contentHeightChangeCount = 0
    private var contentHeightTotalDeltaPt: Double = 0
    private var contentHeightMaxDeltaPt: Double = 0
    private var offsetJumpCount = 0
    private var offsetJumpMaxPt: Double = 0
    private var scrollCallbacks = 0
    private var prepends = 0
    private var streamTicks = 0
    private var streamTicksWhileScrolling = 0
    private var fullUpdates = 0
    private var fullUpdatesWhileScrolling = 0
    private var pendingIdleFlush: DispatchWorkItem?

    private init() {
        guard Self.enabled else { return }
        NotificationCenter.default.addObserver(
            forName: UIApplication.willResignActiveNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            self?.suspended = true
            self?.lastFrameTimestamp = 0
            self?.turnStart = 0
            self?.flush()
        }
        NotificationCenter.default.addObserver(
            forName: UIApplication.didBecomeActiveNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            self?.suspended = false
            self?.lastFrameTimestamp = 0
            self?.turnStart = 0
        }
    }

    struct Token {
        fileprivate let name: StaticString
        fileprivate let state: OSSignpostIntervalState
        fileprivate let start: CFTimeInterval?

        func end() {
            if let start {
                let elapsedMs = (CACurrentMediaTime() - start) * 1000.0
                ScrollMetrics.shared.recordPhase(String(describing: name), ms: elapsedMs)
            }
            ScrollMetrics.signposter.endInterval(name, state)
        }
    }

    static func begin(_ name: StaticString) -> Token {
        let state = signposter.beginInterval(name)
        let start: CFTimeInterval? = (enabled && Thread.isMainThread) ? CACurrentMediaTime() : nil
        return Token(name: name, state: state, start: start)
    }

    func beginIfNeeded() {
        guard Self.enabled, !active else { return }
        active = true
        lastFrameTimestamp = 0
        let link = CADisplayLink(target: self, selector: #selector(onFrame(_:)))
        link.add(to: .main, forMode: .common)
        displayLink = link
        installRunLoopObserver()
    }

    func beginScroll(table: UITableView) {
        guard Self.enabled else { return }
        beginIfNeeded()
        pendingIdleFlush?.cancel()
        scrolling = true
        lastOffsetY = table.contentOffset.y
        lastOffsetStep = nil
        lastContentHeight = table.contentSize.height
    }

    func didScroll(table: UITableView) {
        guard Self.enabled else { return }
        let isMoving = table.isDragging || table.isDecelerating
        if isMoving && !scrolling {
            beginScroll(table: table)
        }
        guard isMoving else { return }
        scrollCallbacks += 1
        let y = table.contentOffset.y
        let h = table.contentSize.height
        if let prevH = lastContentHeight {
            let dh = abs(Double(h - prevH))
            if dh > 1.0 {
                contentHeightChangeCount += 1
                contentHeightTotalDeltaPt += dh
                if dh > contentHeightMaxDeltaPt { contentHeightMaxDeltaPt = dh }
            }
        }
        if let prevY = lastOffsetY {
            let step = y - prevY
            if let prevStep = lastOffsetStep {
                let reversed = (step > 0 && prevStep < 0) || (step < 0 && prevStep > 0)
                let mag = abs(Double(step))
                let prevMag = abs(Double(prevStep))
                if mag > 120.0 && (reversed || mag > max(prevMag * 3.0, 160.0)) {
                    offsetJumpCount += 1
                    if mag > offsetJumpMaxPt { offsetJumpMaxPt = mag }
                }
            }
            if abs(step) > 0.5 { lastOffsetStep = step }
        }
        lastOffsetY = y
        lastContentHeight = h
    }

    func endScroll() {
        guard Self.enabled else { return }
        scrolling = false
        lastOffsetY = nil
        lastOffsetStep = nil
        lastContentHeight = nil
        flush()
    }

    func recordPrepend() {
        guard Self.enabled else { return }
        beginIfNeeded()
        prepends += 1
    }

    func recordFullUpdate() {
        guard Self.enabled else { return }
        beginIfNeeded()
        fullUpdates += 1
        if scrolling { fullUpdatesWhileScrolling += 1 }
        scheduleIdleFlush()
    }

    func recordStreamTick() {
        guard Self.enabled else { return }
        beginIfNeeded()
        streamTicks += 1
        if scrolling { streamTicksWhileScrolling += 1 }
        scheduleIdleFlush()
    }

    /// Defers JSON serialization until scrolling and rapid updates settle so flushing never contaminates measured frames.
    private func scheduleIdleFlush() {
        guard !scrolling, outputPath != nil else { return }
        pendingIdleFlush?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self, !self.scrolling else { return }
            self.flush()
        }
        pendingIdleFlush = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.6, execute: work)
    }

    private func recordPhase(_ name: String, ms: Double) {
        guard active else { return }
        overall.phases[name, default: PhaseBucket()].add(ms)
        if scrolling {
            whileScrolling.phases[name, default: PhaseBucket()].add(ms)
        }
    }

    @objc private func onFrame(_ link: CADisplayLink) {
        guard !suspended else { return }
        let ts = link.timestamp
        defer { lastFrameTimestamp = ts }
        guard lastFrameTimestamp > 0 else { return }
        let dtSec = ts - lastFrameTimestamp
        guard dtSec > 0 else { return }
        let dtMs = dtSec * 1000.0
        let targetMs = max((link.targetTimestamp - ts) * 1000.0, 8.333)
        let hitch = max(0.0, dtMs - targetMs - 0.5)

        overall.frameDeltasMs.append(dtMs)
        overall.frameDurationS += dtSec
        overall.hitchTotalMs += hitch

        if scrolling {
            whileScrolling.frameDeltasMs.append(dtMs)
            whileScrolling.frameDurationS += dtSec
            whileScrolling.hitchTotalMs += hitch
        }
    }

    private func installRunLoopObserver() {
        guard runLoopObserver == nil else { return }
        let activities: CFRunLoopActivity = [.afterWaiting, .beforeTimers, .beforeWaiting]
        let observer = CFRunLoopObserverCreateWithHandler(kCFAllocatorDefault, activities.rawValue, true, 0) { [weak self] _, activity in
            guard let self, self.active, !self.suspended else { return }
            let now = CACurrentMediaTime()
            if activity == .afterWaiting || (activity == .beforeTimers && self.turnStart == 0) {
                self.turnStart = now
            } else if activity == .beforeWaiting, self.turnStart > 0 {
                let busyMs = (now - self.turnStart) * 1000.0
                self.turnStart = 0
                if busyMs >= 0.05 {
                    self.overall.mainTurnsMs.append(busyMs)
                    if self.scrolling {
                        self.whileScrolling.mainTurnsMs.append(busyMs)
                    }
                }
            }
        }
        if let observer {
            CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
            runLoopObserver = observer
        }
    }

    func flush() {
        guard Self.enabled, active, let outputPath else { return }
        pendingIdleFlush?.cancel()
        pendingIdleFlush = nil
        let report: [String: Any] = [
            "scenario": scenario,
            "scroll_callbacks": scrollCallbacks,
            "prepends": prepends,
            "stream_ticks": streamTicks,
            "stream_ticks_while_scrolling": streamTicksWhileScrolling,
            "full_updates": fullUpdates,
            "full_updates_while_scrolling": fullUpdatesWhileScrolling,
            "jumps": [
                "content_height_changes": contentHeightChangeCount,
                "content_height_total_delta_pt": round2(contentHeightTotalDeltaPt),
                "content_height_max_delta_pt": round2(contentHeightMaxDeltaPt),
                "offset_jumps": offsetJumpCount,
                "offset_jump_max_pt": round2(offsetJumpMaxPt),
            ],
            "overall": summarize(overall),
            "scrolling": summarize(whileScrolling),
        ]
        guard let data = try? JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys]) else {
            return
        }
        try? data.write(to: URL(fileURLWithPath: outputPath), options: .atomic)
    }

    private func summarize(_ w: WindowStats) -> [String: Any] {
        let frames = w.frameDeltasMs.sorted()
        let turns = w.mainTurnsMs.sorted()
        let dur = max(w.frameDurationS, 0.001)
        var phaseSummary: [String: Any] = [:]
        for (name, bucket) in w.phases {
            let sorted = bucket.samplesMs.sorted()
            phaseSummary[name] = [
                "count": sorted.count,
                "total_ms": round2(bucket.totalMs),
                "p95_ms": round2(percentile(sorted, 0.95)),
                "max_ms": round2(bucket.maxMs),
            ]
        }
        return [
            "frames": frames.count,
            "duration_s": round2(w.frameDurationS),
            "hitch_ms_per_s": round2(w.hitchTotalMs / dur),
            "frame_p50_ms": round2(percentile(frames, 0.50)),
            "frame_p95_ms": round2(percentile(frames, 0.95)),
            "frame_p99_ms": round2(percentile(frames, 0.99)),
            "frame_max_ms": round2(frames.last ?? 0),
            "frames_over_8ms": frames.filter { $0 > 8.333 }.count,
            "frames_over_16ms": frames.filter { $0 > 16.667 }.count,
            "main_turns": turns.count,
            "main_turn_p50_ms": round2(percentile(turns, 0.50)),
            "main_turn_p95_ms": round2(percentile(turns, 0.95)),
            "main_turn_p99_ms": round2(percentile(turns, 0.99)),
            "main_turn_max_ms": round2(turns.last ?? 0),
            "main_turns_over_8ms": turns.filter { $0 > 8.333 }.count,
            "main_turns_over_16ms": turns.filter { $0 > 16.667 }.count,
            "phases": phaseSummary,
        ]
    }

    private func percentile(_ sorted: [Double], _ p: Double) -> Double {
        guard !sorted.isEmpty else { return 0 }
        let idx = min(sorted.count - 1, max(0, Int(Double(sorted.count - 1) * p)))
        return sorted[idx]
    }

    private func round2(_ v: Double) -> Double {
        (v * 100.0).rounded() / 100.0
    }
}
