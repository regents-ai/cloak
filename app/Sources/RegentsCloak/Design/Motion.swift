import SwiftUI

/// The app's two speeds. A press, hover or switch answers at `quick`;
/// anything that appears, leaves or changes size moves at `settle`.
enum Motion {
    static let quick = Animation.snappy(duration: 0.15)
    static let settle = Animation.smooth(duration: 0.25)
}

/// The small green tick that marks something finishing: a download landing,
/// a message sent. It bounces once as it appears, and only appears for
/// people who asked macOS to reduce motion.
struct DoneTick: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var landed = false

    var body: some View {
        Image(systemName: "checkmark.circle.fill")
            .foregroundStyle(Tone.ready.color)
            .symbolEffect(.bounce, options: .nonRepeating, value: landed)
            .transition(reduceMotion ? .opacity : .scale(scale: 0.6).combined(with: .opacity))
            .onAppear { if !reduceMotion { landed = true } }
            .accessibilityLabel("Done")
    }
}
