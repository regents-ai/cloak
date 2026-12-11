import SwiftUI

struct IMDWorkspaceView: View {
    let store: IMDStore
    let connection: IMDConnection
    let chatAvailable: Bool
    let openDraft: (String) -> Void
    @State private var input = ""
    @State private var limit = 25

    var body: some View {
        // Only the age label and IMD's Retry-After expiry need a clock. No background fetch.
        let dates = [Date.now, store.snapshot?.asOf.addingTimeInterval(60), store.retryAfter].compactMap { $0 }.sorted()
        TimelineView(.explicit(dates)) { context in
            screen(at: context.date)
        }
        .onChange(of: connection, initial: true) { _, new in store.connect(new) }
        .onDisappear { store.connect(.hidden) }
    }

    private func screen(at now: Date) -> some View {
        VStack(spacing: 0) {
            header(at: now)
            Divider()
            Form {
                if case .blocked(let reason) = connection {
                    Section { Label(reason, systemImage: "network.slash") }
                } else if connection == .needsTor {
                    Section { InlineStartTorBanner(message: "Start Tor to read public IMD data.") }
                }
                if let date = store.retryAfter, date > now {
                    Section { Label("IMD paused reads until \(date.formatted(date: .omitted, time: .standard)).", systemImage: "clock") }
                } else if let failure = store.failure, !store.loading {
                    Section { Label(failure, systemImage: "exclamationmark.triangle").foregroundStyle(.secondary) }
                }
                if store.path.count == 1 { lookup.disabled(!store.canInspect(at: now)) }
                if let snapshot = store.snapshot {
                    if store.path.count > 1 { review(snapshot) }
                    content(snapshot.page)
                } else if store.loading {
                    Section { Text("Reading \(store.route.title) from IMD…").foregroundStyle(.secondary) }
                } else if store.failure == nil {
                    Section { Text("No snapshot yet.").foregroundStyle(.secondary) }
                }
                Section {
                    DisclosureGroup("Public access") {
                        LabeledContent("API", value: "api.imd.fun")
                        if let version = store.version {
                            LabeledContent("Protocol", value: "\(version.protocolVersion) · \(version.commit?.prefix(12) ?? "Build unknown")")
                            LabeledContent("Advertised actions", value: store.capabilities?.summary ?? "Unavailable")
                        }
                        Text("Read only. Cloak hasn’t linked an owner or payer, paired a device or checked a local runtime.")
                            .foregroundStyle(.secondary)
                    }
                }
            }
            .formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
            .id(store.route)
        }
    }

    private func header(at now: Date) -> some View {
        let policy = HStack {
            Text("IMD").font(.headline)
            StatusPill("Public · Read only", .off, symbol: "globe")
            switch connection {
            case .tor: StatusPill("Tor", .working)
            case .direct: StatusPill("Direct HTTPS", .working)
            default: StatusPill("Reads paused", .attention)
            }
        }.fixedSize()
        let refresh = HStack {
            if let snapshot = store.snapshot {
                if isStale(snapshot, at: now) { StatusPill("Last known", .attention).fixedSize() }
                Text(snapshot.asOf, format: .dateTime.year().month().day().hour().minute().second())
                    .font(.caption).monospacedDigit().foregroundStyle(.secondary)
            }
            if store.loading {
                ProgressView().controlSize(.small)
                Button("Cancel", action: store.cancel).buttonStyle(.cloakPush).fixedSize()
            } else {
                Button(store.failure == nil ? "Refresh" : "Retry", action: store.refresh)
                    .buttonStyle(.cloakPush).fixedSize().disabled(!store.canRead(at: now))
                    .accessibilityIdentifier("cloak.imd.refresh")
            }
        }
        let sections = Picker("IMD section", selection: Binding(get: { store.path.first ?? .workers }, set: {
            input = ""; limit = 25; store.show($0)
        })) {
            ForEach([IMDRoute.workers, .activity], id: \.self) { Text($0.title) }
        }.pickerStyle(.segmented).labelsHidden().fixedSize().accessibilityIdentifier("cloak.imd.section")
        return VStack(alignment: .leading, spacing: 10) {
            ViewThatFits(in: .horizontal) {
                HStack { policy; Spacer(); refresh }
                VStack(alignment: .leading) { policy; refresh }
            }
            if let parent = store.path.dropLast().last {
                let trail = HStack {
                    Button(action: store.back) { Label(parent.title, systemImage: "chevron.backward") }
                        .buttonStyle(.cloakPush).keyboardShortcut("[", modifiers: .command)
                        .accessibilityLabel("Back to \(parent.title)")
                    Text(store.route.title).font(.headline)
                }
                ViewThatFits(in: .horizontal) {
                    HStack { sections; trail }
                    VStack(alignment: .leading) { sections; trail }
                }
            } else { sections }
        }
        .frame(maxWidth: 748, alignment: .leading).padding(.horizontal, 16).padding(.vertical, 10)
    }

    private func isStale(_ snapshot: IMDSnapshot, at date: Date) -> Bool {
        !store.available || store.failure != nil || snapshot.stale(at: date)
    }

    private var lookup: some View {
        let workers = store.route == .workers
        let next = IMDRoute.lookup(input, workers: workers)
        let hint = workers ? "Seat # or 0x address" : "Job ID or Explorer link"
        return Section {
            HStack {
                TextField(hint, text: $input, prompt: Text(hint)).labelsHidden().textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("cloak.imd.lookup")
                    .onSubmit { if store.canInspect(at: .now), let next { input = ""; store.show(next) } }
                Button(workers ? "Inspect" : "View") {
                    if let next { input = ""; store.show(next) }
                }.buttonStyle(.cloakProminent).fixedSize().disabled(next == nil)
            }
            Text(!input.isEmpty && next == nil ? (workers ? "Enter a seat number or a 42-character address starting with 0x." : "Use a job ID or an explorer.imd.fun job or goal link without extra parameters.") :
                (workers ? "IMD receives the seat number or public address. No wallet connection." : "Use a job ID or a public job or goal link. IMD receives only the ID. Private orders aren’t available."))
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    private func review(_ snapshot: IMDSnapshot) -> some View {
        Section {
            HStack {
                VStack(alignment: .leading, spacing: 4) {
                    Text(snapshot.page.summary).font(.callout.weight(.medium)).monospacedDigit()
                    if let previous = snapshot.previous { Text("Previously · \(previous)").font(.caption).foregroundStyle(.secondary) }
                }
                Spacer()
                Button("Draft in Chat") { openDraft(snapshot.draft(stale: isStale(snapshot, at: .now))) }
                    .buttonStyle(.cloakPush).fixedSize().disabled(!chatAvailable)
                    .help("Prepare an unsent status review in local Chat without public text or identifiers.")
                    .accessibilityIdentifier("cloak.imd.draft")
            }
            if !chatAvailable { Text("Open Chat to unlock drafts.").font(.caption).foregroundStyle(.secondary) }
        }
    }

    @ViewBuilder private func content(_ page: IMDPage) -> some View {
        switch page {
        case .workers(let health, let seats, _):
            Section("Swarm · \(health.agentsOnline) online · \(health.workingNow) working") {
                if seats.isEmpty { Text("IMD listed no seats.") }
                ForEach(seats.prefix(limit)) { seat in
                    row("Seat #\(seat.id)", "\(seat.accepted.formatted()) accepted · \(seat.pending.formatted()) pending",
                        seat.working ? "Working" : "No active job", .worker(seat.id))
                }
                if seats.count > limit { Button("Show more") { limit += 25 } }
            }
        case .wallet(let seats):
            if case .wallet(let address) = store.route {
                Section {
                    Text(address).font(.callout.monospaced()).textSelection(.enabled)
                    if seats.isEmpty { Text("IMD lists no seats for this address.") }
                    ForEach(seats.prefix(limit), id: \.tokenId) { seat in
                        if let id = UInt64(seat.tokenId) {
                            row("Seat #\(id)", "Public record", seat.device.map { $0.online ? "Online" : "Offline" } ?? "No device", .worker(id))
                        }
                    }
                    if seats.count > limit { Button("Show more") { limit += 25 } }
                }
            }
        case .worker(let seat, let standing): worker(seat, standing)
        case .activity(let jobs):
            Section("Recent jobs") {
                if jobs.isEmpty { Text("IMD listed no recent jobs.") }
                ForEach(jobs) { job in
                    row(title(job.objective, fallback: "Untitled job"), "\(job.template ?? "Job") · \(timestamp(job.updatedAt))", imdStatus(job.state), .job(job.id))
                }
            }
        case .job(let job, let result, let records): activity(job, result, records)
        case .goal(let goal):
            Section("Goal") {
                Text(verbatim: title(goal.objective, fallback: "Untitled goal")).textSelection(.enabled)
                progress(goal.items.accepted, of: goal.items.total, unit: "items")
                row("Job and results", goal.jobId.uuidString.lowercased(), imdStatus(goal.state), .job(goal.jobId))
            }
        }
    }

    @ViewBuilder private func worker(_ seat: IMDSeat, _ status: IMDStanding?) -> some View {
        if let status, !status.standing.running.isEmpty {
            Section("Assignments") {
                ForEach(Array(status.standing.running.enumerated()), id: \.offset) { _, assignment in
                    row(title(assignment.objective, fallback: "Assignment"), "View job", "Running", .job(assignment.jobId))
                }
            }
        }
        Section("Worker") {
            if let status {
                LabeledContent("Presence") {
                    pill(status.presence.map { $0.stale ? "Stale heartbeat" : ($0.connected ? "Online" : "Offline") } ?? "Unknown")
                }
                LabeledContent("Intake", value: status.intake ?? "Unknown")
                if let presence = status.presence {
                    if let heartbeat = presence.lastHeartbeatAt { LabeledContent("Last heartbeat", value: timestamp(heartbeat)) }
                    LabeledContent("Worker version", value: presence.daemonVersion ?? "Unknown")
                    let runtimes = presence.runtimes?.map { runtime in
                        runtime.id + (runtime.premiumModel.map { " · \($0.model)" } ?? "")
                    } ?? []
                    LabeledContent("Reported runtimes", value: runtimes.isEmpty ? "None reported" : runtimes.joined(separator: ", "))
                }
                LabeledContent("Enrollment", value: status.enrollment?.status ?? "Unknown")
                LabeledContent("Contract work", value: status.contract.map { $0.qualifies ? "Qualifies" : "Doesn’t qualify" } ?? "Unknown")
                Text("IMD reports these details. Cloak hasn’t checked runtime sign-in or local access.")
                    .font(.caption).foregroundStyle(.secondary)
            } else {
                Label("Status unavailable. Refresh to check this worker’s presence and assignments.", systemImage: "questionmark.circle")
            }
            LabeledContent("Agent ID", value: seat.agentId ?? "Unknown")
            LabeledContent("Outcomes", value: "\(seat.accepted.formatted()) accepted · \(seat.rejected.formatted()) rejected · \(seat.failed.formatted()) failed · \(seat.pending.formatted()) pending")
        }
        Section("Recent work") {
            if seat.work.isEmpty { Text("No submissions listed.") }
            ForEach(Array(seat.work.enumerated()), id: \.offset) { _, work in
                row(title(work.objective, fallback: "Submission"), work.submittedAt.map(timestamp) ?? "Time unknown",
                    imdStatus(work.status ?? ""), work.jobId.map(IMDRoute.job))
            }
        }
    }

    @ViewBuilder private func activity(_ job: IMDJob, _ result: IMDResult?, _ records: IMDRecords?) -> some View {
        let steps = job.nodes ?? []
        Section("Execution") {
            Text(verbatim: title(job.objective, fallback: "Untitled job")).textSelection(.enabled)
            VStack(alignment: .leading, spacing: 3) {
                Text(job.id.uuidString.lowercased()).monospaced().textSelection(.enabled)
                Text("Updated \(timestamp(job.updatedAt))")
            }.font(.caption).foregroundStyle(.secondary)
            if let reason = job.blockedReason { LabeledContent("Blocked", value: reason) }
            progress(steps.filter { $0.state == "accepted" }.count, of: steps.count, unit: "steps")
            ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                let check = step.verdict.map { "\(imdStatus($0.status)) · \($0.evaluation ?? "Scope unknown")" } ?? "No verdict"
                let seat = step.seat.flatMap { UInt64($0.tokenId) }
                row(title(step.key, fallback: "Unnamed step"), check, imdStatus(step.state), seat.map(IMDRoute.worker), fullTitle: true)
            }
        }
        Section("Results") {
            if let result {
                LabeledContent("Result", value: result.complete ? "Complete" : "Incomplete")
                if let delivery = result.delivery {
                    LabeledContent("Delivery", value: delivery.failure ?? delivery.deliveredAt.map(timestamp) ?? delivery.status)
                } else { LabeledContent("Delivery", value: "Unknown") }
                if result.files.isEmpty {
                    LabeledContent("Files", value: "None listed")
                } else {
                    DisclosureGroup("Files (\(result.files.count))") {
                        ForEach(Array(result.files.enumerated()), id: \.offset) { _, file in
                            VStack(alignment: .leading) {
                                Text("\(file.name) · \(file.bytes) \(file.bytes == 1 ? "byte" : "bytes")")
                                Text(verbatim: file.hash).font(.caption.monospaced()).textSelection(.enabled)
                            }
                        }
                    }
                }
            } else { Text("Result and delivery unavailable.") }
            if let records {
                if records.records.isEmpty { Text("No individual chain records listed.") }
                ForEach(Array(records.records.enumerated()), id: \.offset) { _, record in
                    LabeledContent("Chain \(String(record.chainId))") { pill(imdStatus(record.status)) }
                    if let hash = record.txHash { Text(verbatim: hash).font(.caption.monospaced()).textSelection(.enabled) }
                }
            } else { Text("Chain records unavailable.") }
            Text("IMD reports these checks and records. Payment, admission and finality aren’t verified here.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    @ViewBuilder private func progress(_ count: Int, of total: Int, unit: String) -> some View {
        if total > 0 {
            ProgressView(value: Double(count), total: Double(total)) { Text("\(unit.capitalized) accepted") } currentValueLabel: { Text("\(count) of \(total)") }
        }
    }

    private func title(_ text: String?, fallback: String) -> String {
        let value = text?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return value.isEmpty ? fallback : value
    }

    private func timestamp(_ text: String) -> String {
        imdDate(text)?.formatted(date: .abbreviated, time: .standard) ?? "Time unknown"
    }

    private func pill(_ text: String) -> some View {
        let tone: Tone = switch text {
        case "Completed", "Accepted", "Accepting work", "Confirmed": .ready
        case "Running", "Working", "Executing", "Online": .working
        case "Blocked", "Failed", "Rejected": .blocked
        case "Offline", "Unknown", "Stale heartbeat", "Network paused", "Owner paused", "Declining work", "Finishing work": .attention
        default: .off
        }
        return StatusPill(text, tone)
    }

    private func row(_ title: String, _ detail: String, _ status: String, _ target: IMDRoute?, fullTitle: Bool = false) -> some View {
        let text = VStack(alignment: .leading, spacing: 3) {
            Text(verbatim: title).lineLimit(fullTitle ? nil : 2).help(Text(verbatim: title))
            Text(verbatim: detail).font(.caption).monospacedDigit().foregroundStyle(.secondary)
        }
        let actions = HStack {
            pill(status).fixedSize()
            if let target {
                Button(title == target.title ? "Inspect" : target.title) { store.show(target) }
                    .buttonStyle(.cloakPush).controlSize(.small).fixedSize().disabled(!store.canInspect(at: .now))
                    .accessibilityLabel("Inspect \(target.title) · \(title)")
            }
        }
        return ViewThatFits(in: .horizontal) {
            HStack { text; Spacer(); actions }
            VStack(alignment: .leading, spacing: 6) { text; actions }
        }.padding(.vertical, 2)
    }
}
