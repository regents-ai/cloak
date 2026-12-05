#if DARKBLOOM
import CloakDarkbloom
import SwiftUI

/// Isolated 2-second SSE live telemetry section so heartbeat and metric
/// updates never re-evaluate the outer DarkbloomView form or sibling sections.
struct DarkbloomMonitorSection: View {
    let mode: DarkbloomMode
    var idleMaxRAMGB: Int = 0

    var body: some View {
        if let snapshot = mode.snapshot {
            let loadedModels = snapshot.models.filter(\.loaded)
            let routableCount = snapshot.models.filter { $0.registration == "routable" }.count
            let memoryUsed = loadedModels.compactMap(\.memoryGb).reduce(0, +)
            let live = snapshot.liveMetrics
            Section("Live Monitor") {
                LabeledContent("Health") {
                    if snapshot.state == "running" {
                        if mode.setup.job?.mode == .onlyMe {
                            StatusPill("Healthy", .ready)
                        } else if routableCount > 0 {
                            HStack(spacing: 6) {
                                StatusPill("Live", .ready)
                                Text("\(routableCount) \(routableCount == 1 ? "model" : "models")")
                                    .foregroundStyle(.secondary)
                            }
                        } else if snapshot.providerStatus == "untrusted" {
                            StatusPill("Not verified", .attention)
                        } else if let status = snapshot.providerStatus {
                            StatusPill(status.capitalized, .attention)
                        } else {
                            StatusPill("Joining", .working)
                        }
                    } else {
                        StatusPill(snapshot.state.capitalized, .off)
                    }
                }
                if let budget = snapshot.memory.pinBudgetGb {
                    let effectiveBudget = idleMaxRAMGB > 0 ? min(budget, Double(idleMaxRAMGB)) : budget
                    let cloakGB = Double(mode.cloakMemory) / 1_073_741_824
                    let totalRAMGB = Double(ProcessInfo.processInfo.physicalMemory) / 1_073_741_824
                    let combinedGB = cloakGB + memoryUsed
                    VStack(alignment: .leading, spacing: 5) {
                        LabeledContent("Memory") {
                            if snapshot.state == "running", memoryUsed == 0 {
                                Text("0.0 / \(effectiveBudget, format: .number.precision(.fractionLength(1))) GB · loads on demand")
                                    .monospacedDigit()
                                    .foregroundStyle(.secondary)
                            } else {
                                Text("\(memoryUsed, format: .number.precision(.fractionLength(1))) / \(effectiveBudget, format: .number.precision(.fractionLength(1))) GB")
                                    .monospacedDigit()
                                    .foregroundStyle(.secondary)
                            }
                        }
                        ProgressView(value: min(combinedGB, max(totalRAMGB, 1)), total: max(totalRAMGB, 1))
                            .tint(combinedGB > totalRAMGB * 0.85 ? .orange : .green)
                            .accessibilityLabel("Memory")
                        Text("Cloak \(cloakGB, format: .number.precision(.fractionLength(1))) GB + Darkbloom \(memoryUsed, format: .number.precision(.fractionLength(1))) GB of \(totalRAMGB, format: .number.precision(.fractionLength(0))) GB RAM\(idleMaxRAMGB > 0 ? ", capped at \(idleMaxRAMGB) GB" : "")")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    }
                }
                if let tps = live?.resolvedTPS {
                    LabeledContent("Throughput") {
                        Text("\(tps, format: .number.precision(.fractionLength(1))) tokens/s")
                            .monospacedDigit()
                    }
                }
                if let served = live?.resolvedRequests ?? snapshot.activity?.resolvedRequests {
                    LabeledContent("Requests") {
                        if let active = live?.resolvedActive, active > 0 {
                            Text("\(served.formatted()) (\(active) active)")
                                .monospacedDigit()
                        } else {
                            Text(served.formatted())
                                .monospacedDigit()
                                .foregroundStyle(.secondary)
                        }
                    }
                }
                if let sessionEarned = snapshot.activity?.earningsMicroUsd, sessionEarned > 0 {
                    LabeledContent("Session Settled") {
                        Text(DarkbloomCloudEarnings.formatMicroUSD(sessionEarned))
                            .fontWeight(.medium)
                            .foregroundStyle(.green)
                            .monospacedDigit()
                    }
                }
                if let tokens = snapshot.activity?.resolvedTokens, tokens > 0 {
                    LabeledContent("Output Tokens") {
                        Text(tokens.formatted())
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                    }
                }
                if let uptime = live?.uptimeSeconds {
                    LabeledContent("Uptime") {
                        Text(Duration.seconds(uptime).formatted(.units(allowed: [.days, .hours, .minutes], width: .abbreviated)))
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                    }
                } else if let startedAt = snapshot.activity?.startedAt, startedAt > 0, snapshot.state == "running" {
                    let startDate = Date(timeIntervalSince1970: startedAt)
                    LabeledContent("Uptime") {
                        Text(timerInterval: startDate...Date.distantFuture, countsDown: false)
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                    }
                } else if let since = mode.connectedSince {
                    LabeledContent("Connected") {
                        Text(timerInterval: since...Date.distantFuture, countsDown: false)
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                    }
                }
                if let beat = mode.lastHeartbeat {
                    DarkbloomHeartbeatRow(beat: beat)
                }
            }
        }
    }
}

private struct DarkbloomHeartbeatRow: View {
    let beat: Date

    var body: some View {
        TimelineView(.periodic(from: beat, by: 5)) { context in
            let age = max(0, Int(context.date.timeIntervalSince(beat)))
            LabeledContent("Last Update") {
                Text(age < 5 ? "Just now" : "\(age)s ago")
                    .monospacedDigit()
                    .foregroundStyle(age > 15 ? .orange : .secondary)
            }
        }
    }
}
#endif
