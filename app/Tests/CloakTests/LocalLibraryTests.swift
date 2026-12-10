import AppKit
import CloakChat
import CloakControl
import Foundation
import PDFKit
import Testing
@Suite("Local AI Library Indexing, Permissions, Citations, and Grounding")
struct LocalLibraryTests {
    @Test("Places.isDevBundleIdentifier recognizes dev flavors and excludes production")
    func devBundleIdentifiers() {
        #expect(Places.isDevBundleIdentifier("sh.regents.cloak.dev"))
        #expect(Places.isDevBundleIdentifier("sh.regents.cloak.dev.a"))
        #expect(Places.isDevBundleIdentifier("sh.regents.cloak.dev.library"))
        #expect(Places.isDevBundleIdentifier("sh.regents.cloak.dev.wallet-preview"))
        #expect(!Places.isDevBundleIdentifier("sh.regents.cloak"))
        #expect(!Places.isDevBundleIdentifier("sh.regents.cloak.development"))
        #expect(!Places.isDevBundleIdentifier(nil))
        #expect(Places.devLabel(for: "sh.regents.cloak.dev.a") == "A")
        #expect(Places.devLabel(for: "sh.regents.cloak.dev.z") == "Z")
        #expect(Places.devLabel(for: "sh.regents.cloak.dev") == nil)
        #expect(Places.devLabel(for: "sh.regents.cloak.dev.wallet-preview") == nil)
        #expect(Places.devLabel(for: "sh.regents.cloak") == nil)
    }
    @Test("LocalFolderRAGIndex indexes .md/.txt/.pdf, excludes .env secrets, and prunes removed folders")
    func indexingSearchCitationsAndFolderRemoval() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-library-test-\(UUID().uuidString)")
        let folderA = root.appending(path: "FolderA", directoryHint: .isDirectory)
        let folderB = root.appending(path: "FolderB", directoryHint: .isDirectory)
        let dbURL = root.appending(path: "rag.sqlite")
        try FileManager.default.createDirectory(at: folderA, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: folderB, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        try """
        # Residential Lease
        Monthly rent is $2,400 due on the 1st of each month.
        Pets are allowed with landlord approval.
        """.write(to: folderA.appending(path: "lease.md"), atomically: true, encoding: .utf8)
        try """
        Policy Number: POL-88421
        Roadside assistance covers towing up to 100 miles.
        """.write(to: folderA.appending(path: "insurance-policy.txt"), atomically: true, encoding: .utf8)
        try "SECRET_API_KEY=sk-test-never-index\n".write(
            to: folderA.appending(path: ".env"), atomically: true, encoding: .utf8
        )
        try "DB_PASS=supersecret\n".write(
            to: folderA.appending(path: "secrets.yaml"), atomically: true, encoding: .utf8
        )
        let pdfData = try makeVectorPDF(text: "Car Service Invoice\nBrake pads replaced and synthetic oil change completed on 2026-11-18.")
        try pdfData.write(to: folderA.appending(path: "car-service.pdf"))
        try """
        Summer itinerary: Arrive in Kyoto on October 12 for three nights.
        """.write(to: folderB.appending(path: "trip-plan.md"), atomically: true, encoding: .utf8)
        let rag = LocalFolderRAGIndex(databaseURL: dbURL)
        let reportBoth = rag.indexReport(folders: [folderA.path, folderB.path])
        #expect(reportBoth.stats.fileCount == 4)
        #expect(!reportBoth.hasAccessIssues)
        // Secret files never appear in searches.
        let secretHits = rag.search(
            query: "SECRET_API_KEY DB_PASS supersecret",
            folders: [folderA.path, folderB.path],
            refreshIndex: false,
            includeWikilinkNeighbors: false
        )
        #expect(secretHits.isEmpty)
        // PDF search returns p.1 citation and verifies original PDF selection.
        let pdfHits = rag.search(
            query: "brake oil change",
            folders: [folderA.path, folderB.path],
            refreshIndex: false,
            includeWikilinkNeighbors: false
        )
        #expect(pdfHits.contains { $0.relativePath.hasSuffix("car-service.pdf") && $0.citation.hasPrefix("p.1") })
        if let pdfHit = pdfHits.first(where: { $0.relativePath.hasSuffix("car-service.pdf") }) {
            let opened = LocalLibraryOriginal.read(pdfHit, folders: [folderA.path])
            if case .pdf(_, let selection)? = opened {
                #expect(selection.string?.contains("Brake") == true)
            } else {
                Issue.record("Expected verified PDF selection from LocalLibraryOriginal.read")
            }
        }
        // Line-cited Markdown original verification works.
        let leaseHits = rag.search(
            query: "monthly rent",
            folders: [folderA.path, folderB.path],
            refreshIndex: false,
            includeWikilinkNeighbors: false
        )
        #expect(leaseHits.contains { $0.relativePath.hasSuffix("lease.md") && $0.citation.hasPrefix("L") })
        if let leaseHit = leaseHits.first(where: { $0.relativePath.hasSuffix("lease.md") }) {
            let opened = LocalLibraryOriginal.read(leaseHit, folders: [folderA.path])
            if case .text(let text, let range)? = opened {
                #expect((text as NSString).substring(with: range).contains("$2,400"))
            } else {
                Issue.record("Expected verified text range from LocalLibraryOriginal.read")
            }
            // Fails closed when the folder is no longer approved.
            #expect(LocalLibraryOriginal.read(leaseHit, folders: [folderB.path]) == nil)
        }
        // Removing FolderB prunes FolderB chunks immediately on re-index.
        let kyotoBefore = rag.search(
            query: "Kyoto itinerary",
            folders: [folderA.path, folderB.path],
            refreshIndex: false,
            includeWikilinkNeighbors: false
        )
        #expect(!kyotoBefore.isEmpty)
        let reportAfterRemove = rag.indexReport(folders: [folderA.path])
        #expect(reportAfterRemove.stats.fileCount == 3)
        let kyotoAfter = rag.search(
            query: "Kyoto itinerary",
            folders: [folderA.path],
            refreshIndex: false,
            includeWikilinkNeighbors: false
        )
        #expect(kyotoAfter.isEmpty)
    }
    @Test("LocalFolderRAGIndex resolves ancestor symlinks while blocking missing, unreadable, and leaf-swapped files")
    func symlinkCanonicalizationAndAccessChecks() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-lib-perm-\(UUID().uuidString)")
        let realDir = root.appending(path: "RealDocs", directoryHint: .isDirectory)
        let aliasDir = root.appending(path: "AliasDocs")
        let missingDir = root.appending(path: "DoesNotExist", directoryHint: .isDirectory)
        let lockedDir = root.appending(path: "LockedDocs", directoryHint: .isDirectory)
        let dbURL = root.appending(path: "rag.sqlite")
        try FileManager.default.createDirectory(at: realDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: lockedDir, withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(at: aliasDir, withDestinationURL: realDir)
        defer {
            try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: lockedDir.path)
            try? FileManager.default.removeItem(at: root)
        }
        let noteURL = realDir.appending(path: "handbook.md")
        try "Onboarding checklist: finish safety training on day one.".write(
            to: noteURL, atomically: true, encoding: .utf8
        )
        // Lock folder permissions (skip on root/euid=0 if running elevated).
        if geteuid() != 0 {
            try FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: lockedDir.path)
            if case .permissionDenied = LocalFolderRAGIndex.probeFolderAccess(lockedDir.path) {
                // expected
            } else {
                Issue.record("Expected permissionDenied for chmod 000 directory")
            }
        }
        #expect(LocalFolderRAGIndex.probeFolderAccess(missingDir.path) == .missing)
        #expect(LocalFolderRAGIndex.probeFolderAccess(realDir.path) == .readable)
        let rag = LocalFolderRAGIndex(databaseURL: dbURL)
        let report = rag.indexReport(folders: [aliasDir.path, missingDir.path, lockedDir.path])
        #expect(report.stats.fileCount == 1)
        #expect(report.missingFolders.contains(LocalFolderRAGIndex.canonicalPath(missingDir.path)))
        if geteuid() != 0 {
            #expect(report.unreadableFolders.contains(LocalFolderRAGIndex.canonicalPath(lockedDir.path)))
        }
        // Query using alias path still resolves original file via real path OR alias path.
        let hits = rag.search(
            query: "safety training checklist",
            folders: [aliasDir.path],
            refreshIndex: false,
            includeWikilinkNeighbors: false
        )
        #expect(hits.count == 1)
        if let hit = hits.first {
            #expect(LocalLibraryOriginal.read(hit, folders: [aliasDir.path]) != nil)
            #expect(LocalLibraryOriginal.read(hit, folders: [realDir.path]) != nil)
            // Modify source file -> fail-closed staleness check returns nil.
            try "Changed completely.".write(to: noteURL, atomically: true, encoding: .utf8)
            #expect(LocalLibraryOriginal.read(hit, folders: [realDir.path]) == nil)
        }
    }
    @Test("LocalLibraryGrounding bounds prompts cleanly and extracts valid citation indices")
    func groundingPromptAndCitationParsing() {
        let hits = (1...8).map { i in
            LocalFolderRAGHit(
                relativePath: "Folder/doc\(i).md",
                citation: "L1-L5",
                snippet: String(repeating: "word ", count: 300),
                score: Double(10 - i),
                sourceURL: URL(filePath: "/tmp/doc\(i).md"),
                passage: String(repeating: "passage\(i) ", count: 250)
            )
        }
        let bounded = LocalLibraryGrounding.boundedPassages(from: hits, maxCount: 6, maxTotalCharacters: 4_500)
        #expect(!bounded.isEmpty)
        #expect(bounded.count <= 6)
        let prompt = LocalLibraryGrounding.synthesisPrompt(question: "What is the deductible?", hits: Array(hits.prefix(3)))
        #expect(prompt.contains("[1] Folder/doc1.md (L1-L5)"))
        #expect(prompt.contains("[3] Folder/doc3.md (L1-L5)"))
        #expect(prompt.contains("What is the deductible?"))
        #expect(LocalLibraryGrounding.extractCitationIndices(from: "Rent is $2,400 [2], and pets need approval [1, 2]. [99] [0]", upperBound: 3) == [2, 1])
        #expect(LocalLibraryGrounding.parseSelectionIndices(from: "1, 3, 2, 1", upperBound: 4) == [1, 3, 2])
        #expect(LocalLibraryGrounding.parseSelectionIndices(from: "NONE", upperBound: 4) == [])
    }
    private func makeVectorPDF(text: String) throws -> Data {
        let data = NSMutableData()
        var mediaBox = CGRect(x: 0, y: 0, width: 612, height: 792)
        guard let consumer = CGDataConsumer(data: data as CFMutableData),
              let cgContext = CGContext(consumer: consumer, mediaBox: &mediaBox, nil)
        else {
            throw NSError(domain: "LocalLibraryTests", code: 1)
        }
        cgContext.beginPDFPage(nil)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: cgContext, flipped: false)
        NSAttributedString(string: text, attributes: [.font: NSFont.systemFont(ofSize: 12)])
            .draw(in: CGRect(x: 40, y: 40, width: 520, height: 700))
        NSGraphicsContext.restoreGraphicsState()
        cgContext.endPDFPage()
        cgContext.closePDF()
        return data as Data
    }
}
