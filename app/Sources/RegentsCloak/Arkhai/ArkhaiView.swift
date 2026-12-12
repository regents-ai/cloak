import CloakChat
import SwiftUI

struct ArkhaiView: View {
    let settings: AppSettings
    let chatAvailable: Bool
    let openChat: (String) -> Void

    fileprivate static func scope(_ settings: AppSettings) -> String {
        "cloak.arkhai.v1.\(settings.securityProfile.rawValue).\(settings.activeProjectProfileID?.uuidString ?? "global")"
    }

    var body: some View {
        let key = Self.scope(settings)
        ArkhaiPlanner(settings: settings, key: key, chatAvailable: chatAvailable, openChat: openChat)
            .id(key)
    }
}

private struct ArkhaiPlanner: View {
    let settings: AppSettings
    let key: String
    let chatAvailable: Bool
    let openChat: (String) -> Void
    @AppStorage private var saved: Data?
    @State private var showSettings = false
    @State private var confirmingClear = false
    @State private var notice: String?
    @State private var pasteRejected = false

    init(settings: AppSettings, key: String, chatAvailable: Bool, openChat: @escaping (String) -> Void) {
        self.settings = settings
        self.key = key
        self.chatAvailable = chatAvailable
        self.openChat = openChat
        _saved = AppStorage(key)
    }

    private var draft: ArkhaiDraft? {
        guard let saved else { return ArkhaiDraft() }
        guard let value = try? JSONDecoder().decode(ArkhaiDraft.self, from: saved), value.validLength,
              value.review.map({ (1...3).contains($0) }) ?? true else { return nil }
        return value
    }

    private var fields: Binding<ArkhaiDraft> {
        Binding(get: { draft ?? ArkhaiDraft() }, set: { value in
            guard let prior = draft else { return }
            var next = value
            pasteRejected = next.quotes.utf8.count > ArkhaiDraft.maxBytes
            if pasteRejected {
                AccessibilityNotification.Announcement(Self.pasteError).post()
                return
            }
            guard next.validLength else {
                notice = "Entry rejected. Use up to 16 characters per number."
                return
            }
            notice = nil
            if prior.review != nil && (next.gpu != prior.gpu || next.count != prior.count || next.hours != prior.hours ||
                                      next.ceiling != prior.ceiling || next.quotes != prior.quotes) {
                next.review = nil
                notice = "Terms changed. Choose a quote again to review it."
            }
            if let encoded = try? JSONEncoder().encode(next) { saved = encoded }
            else { notice = "Cloak couldn’t save this edit. The previous draft is unchanged." }
        })
    }

    var body: some View {
        let value = draft ?? ArkhaiDraft()
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text("Arkhai SCM").font(.headline)
                    Spacer()
                    Button { notice = nil; pasteRejected = false; showSettings.toggle() } label: {
                        Label(showSettings ? "Done" : "Settings", systemImage: showSettings ? "checkmark" : "gearshape")
                    }.buttonStyle(.cloakPush)
                }
                Text("Local draft · \(settings.securityProfile.title)\(settings.offlineSessionEnforced ? " · Offline" : "")")
                    .font(.callout).foregroundStyle(.secondary)
                if !showSettings && draft != nil {
                    let tabs = Picker("Arkhai SCM section", selection: fields.tab) {
                        ForEach(ArkhaiDraft.Tab.allCases, id: \.self) { tab in Text(tab.rawValue).tag(tab) }
                    }.labelsHidden()
                    ViewThatFits(in: .horizontal) {
                        tabs.pickerStyle(.segmented).fixedSize()
                        tabs.pickerStyle(.menu)
                    }
                }
            }.padding(.horizontal, 16).padding(.vertical, 10).frame(maxWidth: .infinity, alignment: .leading).background(.bar)
            Divider()
            TimelineView(.everyMinute) { context in
                let rows = value.compare(at: context.date)
                Form {
                    if let notice { note(notice) }
                    if showSettings {
                        settingsSection
                    } else if draft == nil {
                        note("Cloak couldn’t read this draft. Clear it in Settings to start again.")
                    } else {
                        switch value.tab {
                        case .market: market(value, rows)
                        case .deals: deals(value, rows)
                        case .sell: sell(value)
                        case .agents: agents(value, rows)
                        }
                    }
                }
                .formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
                .id(showSettings ? "settings" : value.tab.rawValue)
            }
        }
        .onChange(of: notice) { _, message in
            if let message { AccessibilityNotification.Announcement(message).post() }
        }
    }

    private var settingsSection: some View {
        Section("Draft storage") {
            Text(verbatim: settings.activeProjectProfile?.name ?? "No project").fontWeight(.medium).fixedSize(horizontal: false, vertical: true)
            note("Cloak saves requests, quotes, reviews and seller estimates on this Mac for the current project and privacy mode. Enter public terms only.")
            note("No SCM adapter, trusted registry, buyer identity or storefront is connected. Connected Apps have no SCM permissions.")
            if saved == nil { note("No draft saved in this mode.") }
            Button("Clear local draft…", role: .destructive) { confirmingClear = true }
                .disabled(saved == nil)
                .confirmationDialog("Clear this project’s Arkhai draft in this mode?", isPresented: $confirmingClear) {
                    Button("Clear local draft", role: .destructive) {
                        saved = nil
                        notice = "Local draft cleared."
                        showSettings = false
                    }
                } message: { Text("Removes the request, quotes, review and seller estimate. Copies in Chat and on the clipboard stay separate.") }
        }
    }

    private static let pasteError = "Paste rejected. Use at most 4,096 bytes. The previous draft remains unchanged."

    @ViewBuilder private func market(_ value: ArkhaiDraft, _ rows: [ArkhaiDraft.Quote]) -> some View {
        Section("Fixed-term VM") {
            note("One VM · No renewal · Total includes fees")
            Picker("GPU", selection: fields.gpu) {
                ForEach(ArkhaiDraft.GPU.allCases, id: \.self) { gpu in Text(gpu.rawValue).tag(gpu) }
            }
            TextField("GPU count", text: fields.count, prompt: Text("1"))
            TextField("Hours", text: fields.hours, prompt: Text("2"))
            TextField("Total limit (USD)", text: fields.ceiling, prompt: Text("8.00"))
            if let issue = value.requestIssue { note(issue) }
            else { Button("Prepare review brief") { fields.tab.wrappedValue = .agents }.buttonStyle(.cloakPush) }
        }
        Section("Public quotes") {
            note("No registry connected. Paste up to three fixed-term quotes, one per line. Use ? for unknown terms.")
            Text(verbatim: ArkhaiDraft.format).font(.callout.monospaced()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            note("Use USD per whole VM, total fees for the term and an expiry in YYYY-MM-DDTHH:mmZ format. Edits clear your review.")
            TextEditor(text: fields.quotes)
                .font(.body.monospaced()).frame(minHeight: 76).autocorrectionDisabled()
                .accessibilityLabel("Public VM quotes")
            if pasteRejected { note(Self.pasteError) }
        }
        if !rows.isEmpty {
            Section("Comparison") {
                note("Sorted by total including fees. \(unknowns)")
                ForEach(rows) { row in
                    VStack(alignment: .leading, spacing: 6) {
                        summary(row)
                        if row.reason == nil {
                            Button(value.review == row.id ? "Open review" : "Review quote") {
                                guard draft == value, value.compare(at: .now).contains(where: { $0.id == row.id && $0.reason == nil }) else {
                                    notice = "Quote changed or expired. Check the current terms."
                                    return
                                }
                                var updated = value
                                updated.review = row.id
                                updated.tab = .deals
                                fields.wrappedValue = updated
                            }.buttonStyle(.cloakPush).accessibilityLabel("Review quote \(row.id)")
                        }
                    }
                }
            }
        }
    }

    @ViewBuilder private func summary(_ row: ArkhaiDraft.Quote) -> some View {
        if row.id > 0 {
            Text(verbatim: row.reference.isEmpty ? "Row \(row.id)" : "Row \(row.id) · \(row.reference)")
                .fontWeight(.medium).fixedSize(horizontal: false, vertical: true)
        }
        if let total = row.total {
            Text(verbatim: "\(ArkhaiDraft.usd(total)) total").font(.headline).monospacedDigit()
            note(row.detail)
        }
        if let reason = row.reason { note("Excluded · \(reason)") }
    }

    private let unknowns = "Availability, delivery, preemption and settlement are unverified."

    private func deals(_ value: ArkhaiDraft, _ rows: [ArkhaiDraft.Quote]) -> some View {
        Section("Local review") {
            if let selected = rows.first(where: { $0.id == value.review }) {
                summary(selected)
                if selected.reason == nil, let limit = value.limit {
                    note("\(value.count) × \(value.gpu.rawValue) · \(value.hours) h · \(ArkhaiDraft.usd(limit)) limit · No renewal")
                    note(unknowns)
                    Button("Prepare review brief") { fields.tab.wrappedValue = .agents }.buttonStyle(.cloakProminent)
                }
                Button("Clear review") { fields.review.wrappedValue = nil }
            } else {
                note("Choose a matching quote in Market to review its terms here.")
            }
            Button("Open Market") { fields.tab.wrappedValue = .market }
            note("A review starts no negotiation, creates no agreement and authorizes no funding or access. Cloak has no delivery, usage or billing records.")
        }
    }

    private func sell(_ value: ArkhaiDraft) -> some View {
        Section("Seller estimate") {
            TextField("VM hourly floor (USD)", text: fields.floor)
            TextField("Hours", text: fields.sellHours)
            if let gross = value.gross {
                Text(verbatim: "\(gross) gross before fees").font(.headline).monospacedDigit()
            } else { note("Enter a positive hourly price with up to two decimals and 1–9,999 whole hours.") }
            note("No storefront connected. This estimate reserves no capacity and publishes no listing.")
        }
    }

    private func agents(_ value: ArkhaiDraft, _ rows: [ArkhaiDraft.Quote]) -> some View {
        Section("Review brief") {
            if let selected = rows.first(where: { $0.id == value.review }) {
                if let reason = selected.reason {
                    note("Row \(selected.id) excluded from this brief. \(reason)")
                } else { note("Row \(selected.id) under review · No agreement or payment") }
            }
            if let brief = value.brief(rows) {
                Text(verbatim: brief).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                note("Only matching terms enter the brief. Seller references stay here. Local Chat may append to an unsent draft. Nothing is sent or authorized.")
                TMFlowLayout(spacing: 8) {
                    Button("Draft in Local Chat") {
                        if let current = checkedBrief(brief) { openChat(current) }
                    }.buttonStyle(.cloakProminent).disabled(!chatAvailable)
                    CopyButton("Copy brief") { checkedBrief(brief) }
                }
                if !chatAvailable { note("Local Chat is unavailable. Copy the brief to share it manually.") }
                note("Paste any public quote lines back into Market for comparison.")
            } else {
                note("Complete the request in Market before preparing a brief.")
            }
            Button("Open Market") { fields.tab.wrappedValue = .market }
        }
    }

    private func checkedBrief(_ brief: String) -> String? {
        guard key == ArkhaiView.scope(settings), let current = draft, current.brief(current.compare(at: .now)) == brief else {
            notice = "Terms changed or expired. Review the updated brief."
            return nil
        }
        return brief
    }

    private func note(_ message: String) -> some View {
        Text(verbatim: message).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
    }
}
