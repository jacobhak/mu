import Foundation

@main
@MainActor
struct DevicePreferencesTests {
    static func main() {
        defaultsApplyWhenNothingIsSaved()
        transcriptAndStatusChoicesPersist()
        notificationChoicesPersistIndependently()
        writesNotifyObserversAfterSaving()
        appearanceChoicesPersist()
        unknownSavedAppearanceFallsBack()
        customPalettePersists()
        unreadableColorsAreReplaced()
        surfaceDoesNotBlendPastReadableContrast()
        print("DevicePreferencesTests passed")
    }

    private static func reopenDefaults(write: (UserDefaults) -> Void, read: (UserDefaults) -> Void) {
        let suite = "mu.device.test.\(UUID().uuidString)"
        let first = UserDefaults(suiteName: suite)!
        defer { first.removePersistentDomain(forName: suite) }
        write(first)
        read(UserDefaults(suiteName: suite)!)
    }

    private static func defaultsApplyWhenNothingIsSaved() {
        reopenDefaults(write: { _ in }, read: { defaults in
            precondition(!TranscriptSetting.showThinking.isEnabled(in: defaults))
            for setting in [TranscriptSetting.showProject, .showModel, .showThinkingLevel, .showMode] {
                precondition(setting.isEnabled(in: defaults), "\(setting) should default on")
            }
            precondition(NotificationSetting.waitingAlerts.isEnabled(in: defaults))
            precondition(NotificationSetting.waitingHaptics.isEnabled(in: defaults))
            precondition(!NotificationSetting.finishedAlerts.isEnabled(in: defaults))
            precondition(!NotificationSetting.finishedHaptics.isEnabled(in: defaults))
            precondition(DeviceAppearance.theme(in: defaults) == .system)
            precondition(DeviceAppearance.textSize(in: defaults) == .system)
        })
    }

    private static func transcriptAndStatusChoicesPersist() {
        for changed in TranscriptSetting.allCases {
            var expected: [TranscriptSetting: Bool] = [:]
            reopenDefaults(write: { defaults in
                for setting in TranscriptSetting.allCases { expected[setting] = setting.isEnabled(in: defaults) }
                expected[changed]!.toggle()
                changed.store(expected[changed]!, in: defaults)
            }, read: { defaults in
                for setting in TranscriptSetting.allCases {
                    precondition(setting.isEnabled(in: defaults) == expected[setting], "\(setting) after changing \(changed)")
                }
            })
        }
    }

    private static func notificationChoicesPersistIndependently() {
        for changed in NotificationSetting.allCases {
            reopenDefaults(write: { defaults in
                changed.store(!changed.isEnabled(in: defaults), in: defaults)
            }, read: { defaults in
                precondition(AgentNotification.waiting.showsBanner(in: defaults) == (changed != .waitingAlerts),
                             "Waiting banner after changing \(changed)")
                precondition(AgentNotification.waiting.playsHaptic(in: defaults) == (changed != .waitingHaptics),
                             "Waiting haptic after changing \(changed)")
                precondition(AgentNotification.finished.showsBanner(in: defaults) == (changed == .finishedAlerts),
                             "Finished banner after changing \(changed)")
                precondition(AgentNotification.finished.playsHaptic(in: defaults) == (changed == .finishedHaptics),
                             "Finished haptic after changing \(changed)")
            })
        }
    }

    @MainActor
    private final class PreferenceObserver {
        let defaults: UserDefaults
        var snapshots: [Bool] = []

        init(_ defaults: UserDefaults) { self.defaults = defaults }
    }

    private static func writesNotifyObserversAfterSaving() {
        reopenDefaults(write: { defaults in
            let observer = PreferenceObserver(defaults)
            let token = NotificationCenter.default.addObserver(forName: DevicePreferences.changed, object: nil, queue: nil) { _ in
                MainActor.assumeIsolated {
                    observer.snapshots.append(TranscriptSetting.showThinking.isEnabled(in: observer.defaults))
                }
            }
            defer { NotificationCenter.default.removeObserver(token) }
            TranscriptSetting.showThinking.store(true, in: defaults)
            TranscriptSetting.showThinking.store(false, in: defaults)
            precondition(observer.snapshots == [true, false])
        }, read: { _ in })
    }

    private static func appearanceChoicesPersist() {
        for theme in DeviceAppearance.Theme.allCases {
            for size in DeviceAppearance.TextSize.allCases {
                reopenDefaults(write: { defaults in
                    theme.store(in: defaults)
                    size.store(in: defaults)
                }, read: { defaults in
                    precondition(DeviceAppearance.theme(in: defaults) == theme)
                    precondition(DeviceAppearance.textSize(in: defaults) == size)
                })
            }
        }
        precondition(DeviceAppearance.TextSize.system.scale == 1)
        precondition(DeviceAppearance.TextSize.smaller.scale == 0.9)
        precondition(DeviceAppearance.TextSize.larger.scale == 1.15)
    }

    private static func unknownSavedAppearanceFallsBack() {
        reopenDefaults(write: { defaults in
            defaults.set("Sepia", forKey: "mu.device.theme")
            defaults.set("Huge", forKey: "mu.device.textSize")
            defaults.set(0x1000000, forKey: "mu.device.palette.background")
        }, read: { defaults in
            precondition(DeviceAppearance.theme(in: defaults) == .system)
            precondition(DeviceAppearance.textSize(in: defaults) == .system)
            precondition(DeviceAppearance.ColorSlot.background.value(in: defaults).label == "#FAF5E9")
        })
    }

    private static func customPalettePersists() {
        reopenDefaults(write: { defaults in
            DeviceAppearance.Theme.custom.store(in: defaults)
            DeviceAppearance.ColorSlot.background.store(.init(0x101010), in: defaults)
            DeviceAppearance.ColorSlot.text.store(.init(0xEEEEEE), in: defaults)
            DeviceAppearance.ColorSlot.accent.store(.init(0x80C0FF), in: defaults)
        }, read: { defaults in
            let palette = DeviceAppearance.customPalette(in: defaults)
            precondition(palette?.background.hex == 0x101010)
            precondition(palette?.surface.hex == 0x1E1E1E)
            precondition(palette?.text.hex == 0xEEEEEE)
            precondition(palette?.accent.hex == 0x80C0FF)
            precondition(palette?.background.prefersDarkInterface == true)
            DeviceAppearance.Theme.system.store(in: defaults)
            precondition(DeviceAppearance.customPalette(in: defaults) == nil)
            DeviceAppearance.Theme.custom.store(in: defaults)
            precondition(DeviceAppearance.customPalette(in: defaults) == palette)
        })
    }

    private static func unreadableColorsAreReplaced() {
        for (background, foreground) in [(0x000000, 0xFFFFFF), (0xFFFFFF, 0x000000)] {
            reopenDefaults(write: { defaults in
                for slot in DeviceAppearance.ColorSlot.allCases { slot.store(.init(background), in: defaults) }
            }, read: { defaults in
                let palette = DeviceAppearance.Palette(in: defaults)
                precondition(palette.text.hex == foreground)
                precondition(palette.accent.hex == foreground)
                precondition(palette.text.contrasts(with: palette.surface))
            })
        }
    }

    private static func surfaceDoesNotBlendPastReadableContrast() {
        let background = DeviceAppearance.RGB(0x757575)
        let white = DeviceAppearance.RGB(0xFFFFFF)
        precondition(white.contrasts(with: background))
        precondition(background.surface(toward: white) == background)
    }
}
